//! Real data for the fuzz targets to damage. Random bytes alone rarely get past the first check.

use std::time::Instant;

use tempfile::TempDir;
use tetherless_client::{Engine, Error, Item, Marks, picture, show::mention};
use tetherless_core::{Change, Header, HeaderId, Leave, Moved, SignedHeader};
use tetherless_crypto::Side;

/// A file that someone could choose their picture from, and all of it.
pub const ICON: &[u8] = include_bytes!("../../apps/desktop/src-tauri/icons/icon.png");
pub const WHOLE: picture::Part = picture::Part {
    x: 0,
    y: 0,
    side: u32::MAX,
};

/// Everything a small community has sent, and the engine of one member who has it all.
pub struct Community {
    pub member: Engine,
    pub items: Vec<Item>,
    /// Whole frames, as sent over a connection.
    pub frames: Vec<Vec<u8>>,
    pub steps: Vec<Vec<u8>>,
    pub payloads: Vec<Vec<u8>>,
    pub packages: Vec<Vec<u8>>,
    pub invites: Vec<Vec<u8>>,
    _folders: Vec<TempDir>,
}

fn open(folders: &mut Vec<TempDir>) -> Engine {
    let folder = tempfile::tempdir().unwrap();
    let marks = Marks::Folder(folder.path().join("marks"));
    // Only Windows can keep a profile without a passphrase.
    let mut engine = Engine::open_without_waiting(folder.path(), Some("fuzz"), marks).unwrap();
    let relay = "https://relay.example/".into();
    engine
        .set_address([folders.len() as u8; 32], relay)
        .unwrap();
    folders.push(folder);
    engine
}

/// Encodes something as the variant of an enum with this number.
pub fn variant(number: u8, value: &impl serde::Serialize) -> Vec<u8> {
    postcard::to_allocvec(&(number, value)).unwrap()
}

fn give(from: &Engine, to: &mut Engine) {
    let mut items = from.steps_missing_from(&to.step_ids().unwrap()).unwrap();
    items.extend(from.posts_missing_from(&to.post_ids().unwrap()).unwrap());
    for item in items {
        match to.receive(item) {
            Ok(_) | Err(Error::OutOfOrder) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

impl Community {
    pub fn new() -> Self {
        let mut folders = Vec::new();
        let mut owner = open(&mut folders);
        owner.create_community().unwrap();
        let mut others = [0; 4].map(|_| open(&mut folders));
        let (mut packages, mut invites, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
        for joiner in &mut others {
            let invite = owner.create_invite().unwrap();
            let package = joiner.start_join(&invite).unwrap();
            waiting.push(
                owner
                    .check_join(joiner.me(), &invite.secret, &package)
                    .unwrap(),
            );
            packages.push(package);
            invites.push(invite.to_text().into_bytes());
        }
        owner.admit(waiting).unwrap();
        let mut frames = vec![variant(2, &([7u8; 32], &packages[0]))];
        let [mut member, admin, gone, mut leaves] = others;
        give(&owner, &mut member);
        owner.set_admins(vec![admin.me()]).unwrap();
        owner.send("before").unwrap();
        owner.remove(gone.me()).unwrap();
        owner.send("after").unwrap();
        // A step that takes out someone who asked for it.
        give(&owner, &mut leaves);
        leaves.leave(true).unwrap();
        for leave in leaves.leaves_missing_from(&Default::default()) {
            owner.receive(leave).unwrap();
        }
        owner.repair().unwrap();
        assert!(!owner.is_member(leaves.me()));
        // One channel that is there, and one that was deleted.
        let [plans, old] = ["plans", "old"].map(|name| owner.make_channel(name).unwrap());
        owner.rename_channel(plans, "games").unwrap();
        for channel in [plans, old] {
            owner
                .send_to(channel, "in a channel", Instant::now())
                .unwrap();
        }
        // One that answers another and names someone.
        let answered = owner.messages_in(plans).unwrap()[0].number;
        let text = format!("yes {}", mention(member.me()));
        owner
            .answer(plans, &text, Some(answered), Instant::now())
            .unwrap();
        owner.delete_channel(old).unwrap();
        // A step that holds a request to be added back.
        let asked = admin.identity();
        let asked = asked.sign_rejoin(owner.log_tip().unwrap(), packages[1].clone());
        owner.receive(Item::Rejoin(asked.unwrap())).unwrap();
        assert!(owner.needs_repair().unwrap());
        owner.repair().unwrap();
        give(&owner, &mut member);
        assert!(member.is_current());

        let mut items = owner.steps_missing_from(&Default::default()).unwrap();
        let (mut steps, mut payloads) = (Vec::new(), Vec::new());
        for item in &items {
            if let Item::Step { signed, payload } = item {
                steps.push(signed.clone());
                payloads.extend(payload.clone());
            }
        }
        items.extend(owner.posts_missing_from(&Default::default()).unwrap());
        let me = member.identity();
        let rejoin = me
            .sign_rejoin(member.log_tip().unwrap(), packages[0].clone())
            .unwrap();
        items.push(Item::Rejoin(rejoin));
        // Someone who wants to leave.
        let adds = |step: &Vec<u8>| {
            let header = SignedHeader::decode(step)?.header;
            header.adds(admin.me()).then(|| header.id())
        };
        let leave = Leave {
            community: owner.community().unwrap(),
            tip: owner.log_tip().unwrap(),
            added: steps.iter().filter_map(adds).collect(),
            requests: vec![[7; 32]],
            public_key: Vec::new(),
            signature: Vec::new(),
        };
        let leave = Item::Leave(admin.identity().sign_leave(leave).unwrap());
        owner.receive(leave.clone()).unwrap();
        assert!(owner.is_leaving(admin.me()));
        items.push(leave);
        let moved = Moved {
            number: 1,
            copy: [7; 16],
            stays: false,
        };
        let tip = member.log_tip().unwrap();
        let moving = me.sign_move(tip, packages[0].clone(), moved).unwrap();
        items.push(Item::Move(moving, moved));
        items.extend(owner.addresses_missing_from(&Default::default()).unwrap());
        owner.set_my_name("Owner").unwrap();
        items.extend(owner.names_missing_from(&Default::default()).unwrap());
        let face = picture::make(&picture::open(ICON).unwrap(), WHOLE).unwrap();
        owner.set_my_picture(Some(face)).unwrap();
        items.extend(owner.signed_picture(owner.me()).unwrap());
        // The step that takes them out holds what they signed.
        let before = owner.step_ids().unwrap();
        owner.repair().unwrap();
        assert!(!owner.is_member(admin.me()));
        items.extend(owner.steps_missing_from(&before).unwrap());
        // One that lets them in again, though another step had removed them.
        let forgives = vec![
            Change::Forgive(admin.me(), vec![HeaderId([7; 32])]),
            Change::Add(admin.me()),
        ];
        let header = Header::child(owner.log_tip().unwrap(), owner.me(), forgives, [7; 32]);
        let signed = owner.identity().sign_header(header).unwrap();
        steps.push(signed.encode());
        let proof = me.prove_connection(Side::Dialler, &[7; 32]).unwrap();
        frames.extend([
            variant(
                0,
                &(
                    member.community().unwrap(),
                    &proof,
                    Some([7u8; 32]),
                    vec![(0u8, vec![1u8, 0, 0, 0]), (9, vec![7])],
                ),
            ),
            variant(1, &(&proof, vec![(0u8, vec![1u8, 0, 0, 0])])),
            variant(3, &member.step_ids().unwrap()),
            variant(5, &member.post_ids().unwrap()),
            variant(8, &owner.address_dates().unwrap()),
            variant(9, &owner.name_dates().unwrap()),
            variant(10, &owner.leaves()),
            variant(11, &owner.picture_dates().unwrap()),
            variant(7, &member.post_ids().unwrap().first().unwrap()),
        ]);
        frames.extend(items.iter().map(|item| variant(6, item)));
        Self {
            member,
            items,
            frames,
            steps,
            payloads,
            packages,
            invites,
            _folders: folders,
        }
    }
}

impl Default for Community {
    fn default() -> Self {
        Self::new()
    }
}

/// Turns the fuzzer's bytes into something to parse: either as they are, or as a list of edits to
/// something real.
pub fn damage(data: &[u8], real: &[Vec<u8>]) -> Vec<u8> {
    let [choice, which, edits @ ..] = data else {
        return data.to_vec();
    };
    if choice % 4 == 0 {
        return data[1..].to_vec();
    }
    let mut out = real[*which as usize % real.len()].clone();
    for edit in edits.chunks_exact(4) {
        if out.is_empty() {
            break;
        }
        // Lengths and versions are near the start, so aim there half of the time.
        let place = usize::from(u16::from_le_bytes([edit[1], edit[2]]));
        let end = if edit[0] & 1 == 0 {
            out.len()
        } else {
            out.len().min(64)
        };
        let place = place % end;
        match (edit[0] >> 1) % 5 {
            0 | 1 => out[place] = edit[3],
            2 => out[place] ^= 1 << (edit[3] % 8),
            3 => out.insert(place, edit[3]),
            _ => out.truncate(place),
        }
    }
    out
}
