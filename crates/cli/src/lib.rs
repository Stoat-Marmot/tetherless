//! A plain text client for testing. Reads commands from one stream and prints to another.

use std::{io, time::Duration};

use tetherless_client::{
    Engine, Error, Event, Message, Node, Stats,
    show::{printable, short, with_names},
    stats::{MAX_COUNTED, Times},
};
use tetherless_core::{ChannelId, MemberId, Rank};
use tetherless_crypto::{Invite, safety_number};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    sync::broadcast::error::RecvError,
};

const HELP: &str = "\
/create            start a community
/invite            make a single-use invite, valid for 24 hours
/join INVITE       join a community
/members           list members and who is connected
/history           show all messages, and whether yours have reached anyone
/stats             show delays, and how fast your messages are confirmed
/verify WHO        show the safety number to compare in person or on a call
/verified WHO      record that the numbers matched
/name WHO NAME     set a private nickname
/admins [WHO ...]  set the admins, most senior first
/remove WHO        remove a member
/quit              stop
Anything else is sent to the first channel. WHO is a nickname or the start of an ID.";

const ONLINE: &str = "Connected to a relay.";
const HEARD_NOBODY: &str = "Nobody in the community has answered for over a week. They may just be offline, or you may have been removed. If you were, you need a new invite to come back.";
const OLD_COPY: &str = "This profile was replaced with an older copy, or was put back from a backup. You can read, but not send until the app of an admin who is online adds you back. That happens by itself.";
const OLD_COPY_ALONE: &str = "This profile was replaced with an older copy, or was put back from a backup. You can read, but not send. Only an admin can let you in, and your group has no admin who is staying. If you still have your other PC, make someone an admin there.";

const WRONG_KEYS: &str = "This app's keys do not match the member list. This is a fault in Tetherless. You can read, but not send until the app of an admin who is online gives you new keys. That happens by itself.";
const STUCK: &str = "This app's keys do not match the member list. This is a fault in Tetherless. You can read, but not send. Only an admin's app could give you new keys, and your group has no admin who is staying. The desktop app can delete this group, so that you can make a new one.";

/// Runs until `/quit` or the input ends.
pub async fn run(
    node: &Node,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let mut events = node.events();
    let mut lines = input.lines();
    say(
        &mut output,
        &format!(
            "You are {}. Type /help for commands.",
            node.with(|e| short(e.me()))
        ),
    )
    .await?;
    // Someone who is out needs an invite, and nothing happens by itself.
    let waits = node.with(|e| e.is_member(e.me()) || e.will_be_added_back());
    if waits && node.with(|e| e.has_wrong_keys()) {
        let text = node.with(|e| wrong_keys(e));
        say(&mut output, &text).await?;
    } else if waits && node.with(|e| e.is_old_copy() && e.stopped().is_none()) {
        let alone = node.with(|e| e.nobody_could_add_us_back());
        say(&mut output, if alone { OLD_COPY_ALONE } else { OLD_COPY }).await?;
    }
    let outdated = node.with(|e| {
        let who = e.needs_update_for()?;
        Ok::<_, Error>(
            who.into_iter()
                .map(|id| needs_update(e, id))
                .collect::<Vec<_>>(),
        )
    });
    // Every time, since the event comes only once.
    for text in outdated.unwrap_or_default() {
        say(&mut output, &text).await?;
    }
    if let Some(text) = node.with(|e| e.cannot_follow().map(|who| cannot_follow(e, who))) {
        say(&mut output, &text).await?;
    }
    // It may have connected before we were listening.
    if node.with(|e| e.is_online()) {
        say(&mut output, ONLINE).await?;
    }
    loop {
        if let Some(text) = node.with(cancelled) {
            say(&mut output, &text).await?;
        }
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let line = line.trim();
                if line == "/quit" {
                    return Ok(());
                }
                let reply = match command(node, line).await {
                    Ok(reply) => reply,
                    Err(e) => format!("Error: {e}"),
                };
                if !reply.is_empty() {
                    say(&mut output, &reply).await?;
                }
            }
            event = events.recv() => match event {
                Ok(event) => {
                    if let Some(text) = node.with(|e| describe(e, &event)) {
                        say(&mut output, &text).await?;
                    }
                }
                Err(RecvError::Lagged(_)) => say(&mut output, "Some lines were skipped. See /history.").await?,
                Err(RecvError::Closed) => return Ok(()),
            }
        }
    }
}

async fn say(output: &mut (impl AsyncWrite + Unpin), text: &str) -> io::Result<()> {
    output.write_all(printable(text).as_bytes()).await?;
    output.write_all(b"\n").await?;
    output.flush().await
}

fn label(engine: &Engine, id: MemberId) -> String {
    let name = engine.name(id).ok().flatten();
    let mark = if engine.is_verified(id).unwrap_or(false) {
        " (verified)"
    } else {
        ""
    };
    match name {
        Some(name) => format!("{name} [{}]{mark}", short(id)),
        None => format!("{}{mark}", short(id)),
    }
}

/// Says once that our unused invites are gone.
fn cancelled(engine: &mut Engine) -> Option<String> {
    let count = engine.cancelled_invites().ok().filter(|n| *n > 0)?;
    engine.saw_cancelled().ok()?;
    Some(format!(
        "The group changed, so your unused invites were cancelled ({count})."
    ))
}

fn wrong_keys(engine: &Engine) -> String {
    match engine.is_stuck() {
        true => STUCK.into(),
        false => WRONG_KEYS.into(),
    }
}

fn describe(engine: &Engine, event: &Event) -> Option<String> {
    match event {
        Event::Message(m) => Some(format!(
            "{}<{}> {}{}{}",
            place(engine, m),
            label(engine, m.author),
            words(engine, m),
            partly(m),
            late(m)
        )),
        Event::NeedsUpdate(who) => Some(needs_update(engine, *who)),
        Event::CannotFollow(who) => Some(cannot_follow(engine, *who)),
        Event::CannotConnect(who) => Some(format!(
            "You and {} have versions of Tetherless that cannot connect. One of you needs to update.",
            label(engine, *who)
        )),
        Event::HeardNobody => Some(HEARD_NOBODY.into()),
        Event::Online => Some(ONLINE.into()),
        Event::Joined => Some("You are in the group.".into()),
        Event::Removed if matches!(engine.parting(), Ok(Some(_))) => {
            Some("You are off the member list of the community you left.".into())
        }
        Event::Removed => Some(
            "You were removed from the community. Its messages are deleted from this PC in 7 to 14 days."
                .into(),
        ),
        Event::Deleted => Some("The messages of the community you were in are deleted.".into()),
        Event::Stopped => Some(
            "This profile moved to another PC. You can read here, but nothing is sent or received."
                .into(),
        ),
        Event::MembersChanged | Event::StatusChanged => None,
        Event::CleanupFailed => {
            Some("Old messages and keys could not be deleted. Is the disk full?".into())
        }
        Event::CannotSend => Some(
            "Nothing can be sent, because this PC could not save it first. Is the disk full? \
             It keeps trying."
                .into(),
        ),
        Event::WrongKeys => Some(wrong_keys(engine)),
        Event::WrongMembers => Some(
            "A change to the group was stopped, because the member list and the encryption did not \
             match. This is a fault in Tetherless. The group is as it was before."
                .into(),
        ),
    }
}

/// What else a change by the owner did, if the group was stuck before it.
fn undoes(engine: &Engine) -> &'static str {
    match engine.held_up_by().is_empty() {
        true => "",
        false => {
            " That also undid recent changes that this app could not use. They may have added or \
             removed someone."
        }
    }
}

fn cannot_follow(engine: &Engine, who: MemberId) -> String {
    let who = label(engine, who);
    let undo = match engine.may_undo_newer() {
        true => format!(
            " If you do not trust {who}, removing them lets you go on now. That also undoes what they \
             changed, which may have been removing someone."
        ),
        false => String::new(),
    };
    format!(
        "{who} changed the group with a newer version of Tetherless. You can read, but not send or \
         invite anyone until you have it too.{undo}"
    )
}

fn needs_update(engine: &Engine, who: MemberId) -> String {
    format!(
        "{} sent something that this version cannot show. It will appear once you have a newer \
         version of Tetherless.",
        label(engine, who)
    )
}

/// Where it was said, if that is not the first channel.
fn place(engine: &Engine, m: &Message) -> String {
    let channels = engine.channels().iter().skip(1);
    let channel = channels.into_iter().find(|c| c.id == m.channel);
    channel.map_or(String::new(), |c| format!("# {} ", c.name))
}

fn partly(m: &Message) -> &'static str {
    match m.partly {
        true => " (update Tetherless to see all of this)",
        false => "",
    }
}

fn late(m: &Message) -> &'static str {
    if m.late { " (arrived late)" } else { "" }
}

/// With names where it names people. What it answers is only in the window.
fn words(engine: &Engine, m: &Message) -> String {
    let name = |id: &MemberId| engine.name(*id).ok().flatten().map(|name| (*id, name));
    let names: Vec<_> = m.mentions.iter().filter_map(name).collect();
    let reply = if m.answers.is_some() {
        " (a reply)"
    } else {
        ""
    };
    one_line(&with_names(&m.text, &names)) + reply
}

/// Keeps a message from faking extra lines.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

fn find(engine: &Engine, who: &str) -> Result<MemberId, Error> {
    let roster = engine.roster().ok_or(Error::NotMember)?;
    let mut found = roster.members().iter().copied().filter(|id| {
        let named = engine.name(*id).ok().flatten().is_some_and(|n| n == who);
        named || (who.len() >= 4 && short(*id).starts_with(who))
    });
    match (found.next(), found.next()) {
        (Some(id), None) => Ok(id),
        _ => Err(Error::UnknownPerson),
    }
}

async fn command(node: &Node, line: &str) -> Result<String, Error> {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    Ok(match word {
        "" => String::new(),
        "/help" => HELP.into(),
        "/create" => {
            node.with(|e| e.create_community())?;
            "Community created. You are the owner.".into()
        }
        "/invite" => {
            let invite = node.with(|e| e.create_invite())?;
            format!("Send this privately to one person:\n{}", invite.to_text())
        }
        "/join" => {
            node.join(&Invite::from_text(rest)?).await?;
            String::new()
        }
        "/members" => members(node)?,
        "/history" => node.with(|e| {
            // So the window does not call them new. If that cannot be saved, they are still shown.
            let channels: Vec<_> = match e.channels() {
                [] => vec![ChannelId::GENERAL],
                channels => channels.iter().map(|c| c.id).collect(),
            };
            for channel in &channels {
                let _ = e.read_up_to(*channel, i64::MAX);
            }
            let me = e.me();
            let line = |m: &Message| {
                let state = match (m.author == me && !m.held, m.carried) {
                    (true, true) => " (waiting for someone's app to confirm)",
                    (true, false) => " (nobody confirmed it, and it is no longer being sent)",
                    _ => "",
                };
                format!(
                    "{}<{}> {}{}{}{state}",
                    place(e, m),
                    label(e, m.author),
                    words(e, m),
                    partly(m),
                    late(m)
                )
            };
            let mut lines = Vec::new();
            for channel in channels {
                lines.extend(e.messages_in(channel)?.iter().map(line));
            }
            Ok::<_, Error>(lines.join("\n"))
        })?,
        "/stats" => {
            let stats = node.stats();
            node.with(|e| describe_stats(e, &stats))
        }
        "/verify" => node.with(|e| {
            let who = find(e, rest)?;
            Ok::<_, Error>(format!(
                "Compare this number with {}. Both of you must see the same digits:\n{}",
                label(e, who),
                safety_number(e.me(), who)
            ))
        })?,
        "/verified" => node.with(|e| {
            let who = find(e, rest)?;
            e.set_verified(who, true)?;
            Ok::<_, Error>(format!("Marked {} as verified.", short(who)))
        })?,
        "/name" => {
            let (who, name) = rest.split_once(' ').ok_or(Error::UnknownPerson)?;
            node.with(|e| {
                let who = find(e, who)?;
                e.set_name(who, &printable(name))
            })?;
            "Saved.".into()
        }
        "/admins" => node.with(|e| {
            let admins = rest
                .split_whitespace()
                .map(|w| find(e, w))
                .collect::<Result<Vec<_>, _>>()?;
            let undoes = undoes(e);
            e.set_admins(admins)?;
            Ok::<_, Error>(format!("Admins updated.{undoes}"))
        })?,
        "/remove" => node.with(|e| {
            let who = find(e, rest)?;
            let undoes = undoes(e);
            e.remove(who)?;
            Ok::<_, Error>(format!("Removed {}.{undoes}", short(who)))
        })?,
        _ if word.starts_with('/') => "Unknown command. Type /help.".into(),
        _ => {
            node.send(line)?;
            String::new()
        }
    })
}

fn describe_stats(engine: &Engine, stats: &Stats) -> String {
    let mut lines = vec!["Connections now:".to_string()];
    if stats.connections.is_empty() {
        lines.push("  nobody".into());
    }
    for (id, quality) in &stats.connections {
        let state = match quality {
            Some(q) => format!(
                "{}, {} there and back, {} of {} packets lost",
                if q.relay { "relay" } else { "direct" },
                time(q.delay),
                q.lost,
                q.sent
            ),
            None => "unknown".into(),
        };
        lines.push(format!("  {}: {state}", label(engine, *id)));
    }
    let messages = &stats.messages;
    lines.push(format!(
        "Your messages since starting (up to the last {MAX_COUNTED}):"
    ));
    lines.push(format!("  {} not confirmed yet", messages.waiting));
    let times = |t: &Times| {
        format!(
            "middle {}, 95 in 100 within {}, slowest {}",
            time(t.middle),
            time(t.most),
            time(t.slowest)
        )
    };
    match &messages.at_once {
        Some(t) => lines.push(format!(
            "  {} confirmed by a friend's app: {}",
            t.count,
            times(t)
        )),
        None => lines.push("  0 confirmed by a friend's app".into()),
    }
    if let Some(t) = &messages.later {
        lines.push(format!(
            "  {} more confirmed after reconnecting or sending again: {}",
            t.count,
            times(t)
        ));
    }
    lines.push("Confirmed means their app read it in, not that they saw it.".into());
    lines.join("\n")
}

fn time(time: Duration) -> String {
    match time.as_millis() {
        0 => "under 1 ms".into(),
        ms @ 1..1000 => format!("{ms} ms"),
        _ => format!("{:.1} s", time.as_secs_f64()),
    }
}

fn members(node: &Node) -> Result<String, Error> {
    let online = node.connected();
    node.with(|e| {
        let roster = e.roster().ok_or(Error::NotMember)?;
        let mut people: Vec<_> = roster.members().iter().copied().collect();
        people.sort_by_key(|id| (roster.rank(*id), *id));
        let lines = people.into_iter().map(|id| {
            let role = match roster.rank(id) {
                Rank::OWNER => ", owner",
                Rank::NONE => "",
                _ => ", admin",
            };
            let state = match id == e.me() {
                true => "you",
                false if online.contains(&id) => "connected",
                false => "not connected",
            };
            format!("{}{role}, {state}", label(e, id))
        });
        Ok(lines.collect::<Vec<_>>().join("\n"))
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use tetherless_client::{Marks, show::mention};

    use super::*;

    #[test]
    fn a_reply_says_so_and_has_names() {
        let dir = tempfile::tempdir().unwrap();
        let marks = Marks::Folder(dir.path().join("marks"));
        let mut e = Engine::open_with(dir.path(), None, marks).unwrap();
        e.create_community().unwrap();
        let general = ChannelId::GENERAL;
        e.set_name(e.me(), "Zoe").unwrap();
        let text = format!("one\n{}?", mention(e.me()));
        e.send(&text).unwrap();
        let first = e.messages().unwrap().remove(0);
        assert_eq!(words(&e, &first), "one @Zoe?");
        e.answer(general, "two", Some(first.number), Instant::now())
            .unwrap();
        let last = e.messages().unwrap().pop().unwrap();
        assert_eq!(words(&e, &last), "two (a reply)");
    }
}
