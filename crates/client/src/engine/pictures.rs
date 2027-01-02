//! The picture that each person chose. They are signed and passed on like names, see `tell_name` and
//! `receive_name`.

use tetherless_crypto::{Picture, SignedPicture};

use super::*;
use crate::picture;

/// The picture we chose, and when. It is empty if we took it away.
pub(super) const MINE: &str = "my_picture";
/// The same as `KEEP_MY_NAME`.
pub(super) const KEEP_MINE: &str = "keep_my_picture";
/// How many new ones of one member we take in an hour. Everyone keeps and passes on each.
const MAX_NEW: u32 = 10;

impl Engine {
    /// The picture we chose, if we have one.
    pub fn my_picture(&self) -> Result<Option<Vec<u8>>, Error> {
        let chosen = self.chosen_picture()?.map(|(image, _)| image);
        Ok(chosen.filter(|image| !image.is_empty()))
    }

    fn chosen_picture(&self) -> Result<Option<(Vec<u8>, u64)>, Error> {
        let saved = meta(&self.db, MINE)?;
        let read = saved.map(|bytes| postcard::from_bytes(&bytes).map_err(|_| Error::Damaged));
        read.transpose()
    }

    /// What everyone in our group should see beside our name, in this one and the next. Use
    /// `picture::make` first. `None` takes it away.
    pub fn set_my_picture(&mut self, image: Option<Vec<u8>>) -> Result<(), Error> {
        if image.as_ref().is_some_and(|i| !picture::is_sound(i)) {
            return Err(Error::BadPicture);
        }
        let image = image.unwrap_or_default();
        let last = self.chosen_picture()?;
        let same = match &last {
            Some((last, _)) => *last == image,
            // An old copy of the profile may not know of one that others still have.
            None => image.is_empty() && meta_number(&self.db, KEEP_MINE)?.is_none(),
        };
        if same {
            return Ok(());
        }
        // Even if our clock was ahead then.
        let after = last.map_or(0, |(_, since)| since.saturating_add(1));
        let chosen = (image, self.now().max(after));
        self.together(|engine| {
            set_meta(&engine.db, MINE, &encode(&chosen))?;
            if meta_number(&engine.db, KEEP_MINE)?.is_some() {
                let times = u64::from(CORRECTIONS);
                set_meta(&engine.db, KEEP_MINE, &times.to_le_bytes())?;
            }
            engine.tell_picture()
        })
    }

    /// Signs our picture for this group and passes it on, unless we did already and others can use
    /// that.
    pub(super) fn tell_picture(&mut self) -> Result<(), Error> {
        let (Some((image, mut since)), Some(community), Some(step)) = (
            self.chosen_picture()?,
            self.log.as_ref().map(Log::community),
            self.position,
        ) else {
            return Ok(());
        };
        let me = self.me();
        if !self.is_member(me) {
            return Ok(());
        }
        if let Some(saved) = self.saved_picture(me)?.map(|s| s.picture)
            && saved.since == since
        {
            if self.reach().contains(&saved.step) {
                return Ok(());
            }
            // Some may have it already, and would ignore another one with the same date.
            since = self.now().max(since.saturating_add(1));
        }
        let chosen = encode(&(&image, since));
        let signed = self.me.sign_picture(Picture {
            community,
            image,
            since,
            step,
        })?;
        let tx = Nested::begin(&self.db)?;
        set_meta(&tx, MINE, &chosen)?;
        save(&tx, me, &signed)?;
        tx.commit()?;
        self.outbox.push(Item::Picture(signed));
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// The picture a member chose, from them or someone else.
    pub(super) fn receive_picture(&mut self, signed: SignedPicture) -> Result<(), Error> {
        let (member, picture) = (signed.member(), &signed.picture);
        if self.log.as_ref().map(Log::community) != Some(picture.community)
            || !self.is_member(member)
            || i64::try_from(picture.since).is_err()
            || picture.image.len() > picture::MAX_BYTES
            || !self.reach().contains(&picture.step)
        {
            return Ok(());
        }
        let known = self.picture_dates()?.get(&member).copied();
        let known = match member == self.me() {
            true => known.max(self.chosen_picture()?.map(|(_, since)| since)),
            false => known,
        };
        if known.is_some_and(|since| since >= picture.since) || !self.check.check_picture(&signed) {
            return Ok(());
        }
        // Whatever we leave out now is offered again when we next connect.
        let now = self.now();
        if !is_within(&mut self.new_pictures, member, now, MAX_NEW) {
            return Ok(());
        }
        if !picture.image.is_empty() && !picture::is_sound(&picture.image) {
            return Ok(());
        }
        if member == self.me()
            && let Some(times @ 1..) = meta_number(&self.db, KEEP_MINE)?
            && let Some((image, _)) = self.chosen_picture()?
            && picture.since < i64::MAX as u64
            && self.is_from_before_we_were_back(picture.step)?
        {
            let ours = (image, now.max(picture.since.saturating_add(1)));
            return self.together(|engine| {
                set_meta(&engine.db, KEEP_MINE, &(times - 1).to_le_bytes())?;
                set_meta(&engine.db, MINE, &encode(&ours))?;
                engine.tell_picture()
            });
        }
        let tx = Nested::begin(&self.db)?;
        if member == self.me.id() {
            // We chose it after this copy of the profile was made.
            set_meta(&tx, MINE, &encode(&(&picture.image, picture.since)))?;
        }
        save(&tx, member, &signed)?;
        tx.commit()?;
        self.outbox.push(Item::Picture(signed));
        self.events.push(Event::MembersChanged);
        Ok(())
    }

    /// How new the picture is that we have of each member, also of those who took theirs away.
    pub fn picture_dates(&self) -> Result<BTreeMap<MemberId, u64>, Error> {
        let mut find = self
            .db
            .prepare_cached("SELECT member, since FROM signed_pictures")?;
        let all = find.query_map([], |r| {
            Ok((MemberId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?;
        let mut all: BTreeMap<_, _> = all.collect::<Result<_, _>>()?;
        all.retain(|member, _| self.is_member(*member));
        Ok(all)
    }

    /// The members whose picture a peer lacks, or has an older one of.
    pub fn pictures_missing_from(
        &self,
        have: &BTreeMap<MemberId, u64>,
    ) -> Result<Vec<MemberId>, Error> {
        let mut dates = self.picture_dates()?;
        dates.retain(|member, since| have.get(member).is_none_or(|theirs| *theirs < *since));
        Ok(dates.into_keys().collect())
    }

    /// Someone's picture to pass on, as they signed it.
    pub fn signed_picture(&self, member: MemberId) -> Result<Option<Item>, Error> {
        Ok(self.saved_picture(member)?.map(Item::Picture))
    }

    fn saved_picture(&self, member: MemberId) -> Result<Option<SignedPicture>, Error> {
        let find = "SELECT record FROM signed_pictures WHERE member = ?1";
        let mut find = self.db.prepare_cached(find)?;
        let saved: Option<Vec<u8>> = find.query_row([member.0], |r| r.get(0)).optional()?;
        let read = saved.map(|bytes| postcard::from_bytes(&bytes).map_err(|_| Error::Damaged));
        read.transpose()
    }

    /// Everyone who is or was in the group and has a picture, and when they chose it.
    pub fn pictured(&self) -> Result<BTreeMap<MemberId, u64>, Error> {
        let mut find = self
            .db
            .prepare_cached("SELECT member, since FROM signed_pictures WHERE has_image")?;
        let all = find.query_map([], |r| {
            Ok((MemberId(r.get(0)?), r.get::<_, i64>(1)? as u64))
        })?;
        Ok(all.collect::<Result<_, _>>()?)
    }

    /// The picture of someone who is or was in the group, as they sent it. Use `picture::redraw`
    /// before showing it.
    pub fn picture(&self, member: MemberId) -> Result<Option<Vec<u8>>, Error> {
        let image = self.saved_picture(member)?.map(|s| s.picture.image);
        Ok(image.filter(|image| !image.is_empty()))
    }
}

fn save(db: &Connection, member: MemberId, signed: &SignedPicture) -> Result<(), Error> {
    db.execute(
        "INSERT OR REPLACE INTO signed_pictures VALUES (?1, ?2, ?3, ?4)",
        params![
            member.0,
            signed.picture.since as i64,
            !signed.picture.image.is_empty(),
            encode(signed)
        ],
    )?;
    Ok(())
}
