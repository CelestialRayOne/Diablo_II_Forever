//! The questions of the character select around a game: other mod files, and the host's next game.
use super::row;
use crate::realm_ui::{Cmd, Frontend, PrivatePlay, ReturnTo, SelectEvent, tcpip, worker};
use crate::own_games::again;

/// A roster of two after a game that `cmd` started.
fn after_a_game(cmd: Cmd, followed: bool) -> Frontend {
    let mut front = Frontend::tcpip(true, tcpip::DEFAULT_PORT);
    front.reply(worker::Reply::Characters(vec![row("First"), row("Second")]));
    front.send(cmd);
    let worker::Reply::Joined(mut game) = super::joined_fixture(d2_bnet::session::GameTicket {
        address: std::net::Ipv4Addr::LOCALHOST,
        port: 4000,
        game_hash: 1,
        game_token: 2,
        game_name: String::new(),
        character: Some(("Second".into(), 1)),
    }) else {
        unreachable!()
    };
    game.destination = ReturnTo::CharacterSelect;
    let generation = game.generation;
    front.reply(worker::Reply::Joined(game));
    if followed {
        again::announce();
    }
    front.game_ended(generation, true);
    front.reply(worker::Reply::GameReturned(worker::ReturnedGame::fixture(generation, ReturnTo::CharacterSelect, Vec::new(), vec![row("First"), row("Second")])));
    front.finish_worker_batch().expect("back at the roster");
    front.outbox.clear();
    front
}

fn host() -> Cmd {
    Cmd::HostTcpip { character: "Second".into(), difficulty: 2, public: true, port: 4100, terror_zones: true }
}

#[test]
fn the_host_hosts_the_same_game_again_once_the_select_is_ready() {
    let mut front = after_a_game(host(), true);
    front.stage_entry_blocked = true;
    front.start_next_game();
    assert!(front.outbox.is_empty(), "the scene behind the select still loads");
    front.stage_entry_blocked = false;
    front.start_next_game();
    assert!(matches!(front.outbox.as_slice(), [Cmd::HostTcpip { character, difficulty: 2, public: true, port: 4100, terror_zones: true }] if character == "Second"));
    assert!(matches!(&front.private_play, Some(PrivatePlay::Starting(name)) if name == "Second"));

    let mut front = after_a_game(host(), false);
    front.start_next_game();
    assert!(front.outbox.is_empty(), "a game that just ends is not started again");
}

#[test]
fn a_guest_is_asked_to_follow_and_waits_for_the_host() {
    let mut front = after_a_game(Cmd::JoinTcpip { character: "Second".into(), address: "10.0.0.2".into(), wait: false }, true);
    front.start_next_game();
    assert!(front.outbox.is_empty(), "the player answers first");
    front.answer_follow(true);
    front.start_next_game();
    assert!(matches!(front.outbox.as_slice(), [Cmd::JoinTcpip { address, wait: true, .. }] if address == "10.0.0.2"));

    let mut front = after_a_game(Cmd::JoinTcpip { character: "Second".into(), address: "10.0.0.2".into(), wait: false }, true);
    front.answer_follow(false);
    front.start_next_game();
    assert!(front.follow.is_none() && front.outbox.is_empty());
}

#[test]
fn a_hero_of_other_mod_files_plays_after_one_question() {
    let mut front = Frontend::tcpip(false, tcpip::DEFAULT_PORT);
    let (mut other, max) = row("Second");
    other.mods.warnings.push("Skills differ.".into());
    front.reply(worker::Reply::Characters(vec![row("First"), (other, max)]));
    front.on_select(SelectEvent::Play(0));
    assert!(front.mod_warning.is_none(), "nothing changed for the first hero");
    front.private_play = None;
    front.busy = false;
    front.outbox.clear();

    front.on_select(SelectEvent::Play(1));
    assert!(front.mod_warning.is_some() && front.private_play.is_none() && front.outbox.is_empty());
    front.answer_mod_warning(false);
    assert!(front.private_play.is_none() && front.outbox.is_empty());
    front.on_select(SelectEvent::Play(1));
    front.answer_mod_warning(true);
    assert!(front.private_play.is_some() || !front.outbox.is_empty(), "the hero plays");
    front.private_play = None;
    front.busy = false;
    front.on_select(SelectEvent::Play(1));
    assert!(front.mod_warning.is_none(), "asked once");
}
