//! What to call people. Anyone can choose any name, so two that look alike are marked.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use tetherless_core::MemberId;
use unicode_security::skeleton;

use crate::{
    Engine, Error,
    show::{printable, short},
};

/// What to call someone on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Called {
    /// The private nickname, or else what they chose, or else their code.
    pub name: String,
    /// Their code, if the name could be mistaken for someone else's.
    pub code: Option<String>,
}

impl Called {
    /// With the code if that is needed to tell who it is.
    pub fn whole(&self) -> String {
        match &self.code {
            Some(code) => format!("{} ({code})", self.name),
            None => self.name.clone(),
        }
    }
}

/// What to call everyone, read once for everything on the screen.
pub struct Names {
    me: MemberId,
    nicknames: BTreeMap<MemberId, String>,
    chosen: BTreeMap<MemberId, String>,
    unclear: BTreeSet<MemberId>,
}

impl Names {
    pub fn load(engine: &Engine) -> Result<Self, Error> {
        let mut chosen = engine.chosen_names()?;
        if let Some(name) = engine.my_name()? {
            chosen.insert(engine.me(), name);
        }
        Ok(Self::new(engine.me(), engine.names()?, chosen))
    }

    fn new(
        me: MemberId,
        nicknames: BTreeMap<MemberId, String>,
        chosen: BTreeMap<MemberId, String>,
    ) -> Self {
        let on_one_line = |name: String| {
            let name = printable(&name).replace(['\n', '\t'], " ");
            (!name.trim().is_empty()).then_some(name)
        };
        let all = |names: BTreeMap<MemberId, String>| {
            let names = names.into_iter();
            names.filter_map(|(id, name)| Some((id, on_one_line(name)?)))
        };
        let nicknames = all(nicknames).filter(|(id, _)| *id != me).collect();
        let mut names = Self {
            me,
            nicknames,
            chosen: all(chosen).collect(),
            unclear: BTreeSet::new(),
        };
        names.unclear = names.find_unclear();
        names
    }

    fn find_unclear(&self) -> BTreeSet<MemberId> {
        // Who is called each name on the screen, and who calls themselves that behind a nickname.
        let mut shown: BTreeMap<String, BTreeSet<MemberId>> = BTreeMap::new();
        let mut hidden = shown.clone();
        let mut add = |name: &str, id, is_hidden: bool| {
            let names = if is_hidden { &mut hidden } else { &mut shown };
            for look in looks(name) {
                names.entry(look).or_default().insert(id);
            }
        };
        add("You", self.me, false);
        for (id, name) in &self.nicknames {
            add(name, *id, false);
        }
        for (id, name) in &self.chosen {
            add(name, *id, self.nicknames.contains_key(id));
        }
        let others = |names: &BTreeMap<String, BTreeSet<MemberId>>, look: &str, id| {
            names
                .get(look)
                .is_some_and(|who| who.iter().any(|w| *w != id))
        };
        let people = self.nicknames.keys().chain(self.chosen.keys());
        people
            .copied()
            .filter(|id| *id != self.me)
            .filter(|id| {
                let nickname = self.nicknames.get(id);
                let name = nickname.or_else(|| self.chosen.get(id));
                looks(name.map_or("", |n| n)).iter().any(|look| {
                    others(&shown, look, *id)
                        || nickname.is_none() && others(&hidden, look, *id)
                        || like_a_code(look)
                })
            })
            .collect()
    }

    pub fn of(&self, id: MemberId) -> Called {
        let name = match self.nicknames.get(&id).or_else(|| self.chosen.get(&id)) {
            _ if id == self.me => "You".into(),
            Some(name) => name.clone(),
            None => short(id),
        };
        let code = self.unclear.contains(&id).then(|| short(id));
        Called { name, code }
    }

    /// The private nickname we gave someone.
    pub fn nickname(&self, id: MemberId) -> Option<&str> {
        self.nicknames.get(&id).map(|n| &**n)
    }

    /// What someone calls themselves.
    pub fn chosen(&self, id: MemberId) -> Option<&str> {
        self.chosen.get(&id).map(|n| &**n)
    }
}

/// What a name looks like. Two names that have one of these in common could be mistaken for each
/// other: the same letters in another alphabet, in capitals, or with other signs around them.
fn looks(name: &str) -> BTreeSet<String> {
    let skeleton = |text: &str| skeleton(text).collect::<String>();
    // Capitals can look alike where small letters do not, and the other way around.
    let small = skeleton(&name.to_lowercase());
    let large = skeleton(&skeleton(name).to_lowercase());
    let bare = |look: String| {
        let letters: String = look.chars().filter(|c| c.is_alphanumeric()).collect();
        if letters.is_empty() { look } else { letters }
    };
    // A capital I, a small L and a 1 look the same, so whatever became one of those is an L.
    let found = [small, large].map(|look| bare(look).to_lowercase().replace('i', "l"));
    found.into_iter().filter(|look| !look.is_empty()).collect()
}

/// Whether part of a name could pass for the code of someone. We draw those beside names.
fn like_a_code(look: &str) -> bool {
    /// Fewer than a code has, since nobody counts them.
    const ENOUGH: usize = 12;
    let mut length = 0;
    look.chars().any(|c| {
        length = if DIGITS.contains(&c) { length + 1 } else { 0 };
        length >= ENOUGH
    })
}

/// What the letters and digits of a code look like.
static DIGITS: LazyLock<BTreeSet<char>> = LazyLock::new(|| {
    let each = "0123456789abcdef".chars();
    each.flat_map(|c| looks(&c.to_string()))
        .flat_map(|look| look.chars().collect::<Vec<_>>())
        .collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    const ME: MemberId = MemberId([0xee; 32]);
    const ANN: MemberId = MemberId([0xaa; 32]);
    const BEN: MemberId = MemberId([0xbb; 32]);

    fn names(nicknames: &[(MemberId, &str)], chosen: &[(MemberId, &str)]) -> Names {
        let map = |all: &[(MemberId, &str)]| all.iter().map(|(id, n)| (*id, (*n).into())).collect();
        Names::new(ME, map(nicknames), map(chosen))
    }

    /// Who of the two is marked.
    fn marked(nicknames: &[(MemberId, &str)], chosen: &[(MemberId, &str)]) -> (bool, bool) {
        let names = names(nicknames, chosen);
        (names.of(ANN).code.is_some(), names.of(BEN).code.is_some())
    }

    #[test]
    fn names_that_look_alike_are_marked() {
        for other in [
            "Sam",
            "SAM",
            "sam",
            "S\u{430}m",
            "\u{405}\u{410}\u{41c}",
            "Sarn",
            "S.a m",
            "Sám",
            "Ｓａｍ",
            "Sam 🙂",
        ] {
            assert_eq!(
                marked(&[], &[(ANN, "Sam"), (BEN, other)]),
                (true, true),
                "{other}"
            );
        }
        assert_eq!(marked(&[], &[(ANN, "Iris"), (BEN, "lris")]), (true, true));
        assert_eq!(marked(&[], &[(ANN, "Iris"), (BEN, "IRIS")]), (true, true));
        for (one, other) in [
            ("Griff", "GRlFF"),
            ("MARIA", "MAR1A"),
            ("Maria", "MARlA"),
            ("Alice", "ALlCE"),
            ("Liam", "LlAM"),
        ] {
            assert_eq!(
                marked(&[], &[(ANN, one), (BEN, other)]),
                (true, true),
                "{other}"
            );
        }
        for other in ["Sami", "Pam", "Sam2"] {
            assert_eq!(
                marked(&[], &[(ANN, "Sam"), (BEN, other)]),
                (false, false),
                "{other}"
            );
        }
    }

    #[test]
    fn nobody_can_pass_for_us_or_for_a_code() {
        assert_eq!(marked(&[], &[(ME, "Griff"), (ANN, "grіff")]), (true, false));
        assert_eq!(
            marked(&[], &[(ANN, "Y\u{43e}u"), (BEN, "Yo")]),
            (true, false)
        );
        let code = short(BEN);
        for name in [
            code.clone(),
            format!("Sam ({code})"),
            code.replace('b', "\u{184}"),
        ] {
            assert_eq!(marked(&[], &[(ANN, &name)]), (true, false), "{name}");
        }
        let long = "0l1O\u{430}bcd 1234";
        assert_eq!(marked(&[], &[(ANN, long)]), (true, false));
        assert_eq!(
            names(&[], &[(ME, "Griff"), (ANN, "Griff")]).of(ME).whole(),
            "You"
        );
    }

    #[test]
    fn a_nickname_takes_the_place_of_a_name() {
        let chosen = [(ANN, "Sam"), (BEN, "Sam")];
        let found = names(&[(ANN, "Real\u{202e}\nSam"), (ME, "x")], &chosen);
        assert_eq!(found.of(ANN).whole(), "Real Sam");
        assert_eq!(
            (found.nickname(ANN), found.chosen(ANN)),
            (Some("Real Sam"), Some("Sam"))
        );
        // He still calls himself what she does.
        assert_eq!(found.of(BEN).whole(), format!("Sam ({})", short(BEN)));
        assert_eq!(
            marked(&[(ANN, "One"), (BEN, "Two")], &chosen),
            (false, false)
        );
        assert_eq!(marked(&[(ANN, "Ben")], &[(BEN, "Ben")]), (true, true));
        let nobody = names(&[(ANN, " ")], &[]);
        assert_eq!(nobody.of(ANN).whole(), short(ANN));
    }
}
