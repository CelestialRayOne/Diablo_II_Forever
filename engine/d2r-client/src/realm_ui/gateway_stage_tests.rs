use super::*;
use crate::realm_ui::{Frontend, Reply, RosterTab, Screen};
use d2r_ui::frontend::CharacterRow;

fn look(name: &str, act: Option<u8>) -> Look {
    Look {
        name: name.into(),
        class: 1,
        appearance: [0xff; 11],
        colors: [0xff; 11],
        worn: Vec::new(),
        native_terror: None,
        confirmed_act: act.and_then(ConfirmedAct::from_world_index),
    }
}

fn publish(front: &mut Frontend, looks: Vec<Look>) {
    let rows = looks.iter().map(|l| (CharacterRow {
        name: l.name.clone(), class: l.class, level: 1, expansion: true, ..Default::default()
    }, 0)).collect();
    front.reply(Reply::Looks(looks));
    front.reply(Reply::Characters(rows));
    front.select.selected = Some(0);
}

#[test]
fn same_hero_can_move_to_each_act_after_lobby_reselection() {
    for old in 0..5 {
        for new in 0..5 {
            let mut front = Frontend::default();
            publish(&mut front, vec![look("Hero", Some(old))]);
            let opened = roster(&front.looks);
            let mut acts = vec![None, Some(old + 1), None];
            if old != 0 { acts.push(Some(1)); }
            let shots = [("select-hero".to_string(), 1, Some(0)), ("lobby-Hero".to_string(), 2, Some(0))];
            front.screen = Screen::Lobby;
            publish(&mut front, vec![look("Hero", Some(new))]);
            assert_eq!(front.screen, Screen::Select);
            assert_eq!(opened, roster(&front.looks), "the appearance did not change");
            let who = front.select_stage_input();
            assert_eq!(who, Some(("Hero", ConfirmedAct::from_world_index(new))));
            let view = View::of(&front).unwrap();
            assert_eq!(view.served(&shots, &acts, true), old == new || new == 0);
            let updated = [None, Some(new + 1), None];
            assert!(view.served(&shots, &updated, true));
            assert_eq!(select_shot(who, &shots, &updated), Some((1, Some(0))));
        }
    }
}

#[test]
fn an_existing_destination_uses_its_own_loader_and_a_new_look_does_not_force_reopen() {
    let mut front = Frontend::default();
    publish(&mut front, vec![look("Hero", Some(3)), look("Other", Some(3))]);
    let acts = [None, Some(1), Some(4), None];
    let shots = [("select-hero".into(), 1, Some(0)), ("select-other".into(), 2, Some(0))];
    assert_eq!(select_shot(front.select_stage_input(), &shots, &acts), Some((2, None)));
    front.looks[0].colors[2] = 4;
    assert!(View::of(&front).unwrap().served(&shots, &acts, true));
}

/// Each screen opens only its own stage; another one or another act opens anew.
#[test]
fn a_stage_serves_only_the_screen_and_act_it_was_opened_for() {
    let create = [("create".to_string(), 0, None)];
    let mut front = Frontend::default();
    publish(&mut front, vec![look("Hero", Some(4)), look("Other", None)]);
    let lobby = lobby_on();
    assert_eq!(View::of(&front), Some(View::Roster { act: 5, lobby }));
    front.select.selected = Some(1);
    let roster = View::of(&front).unwrap();
    assert_eq!(roster, View::Roster { act: 1, lobby });
    assert!(roster.served(&[], &[Some(1), None], true) && !roster.served(&[], &[Some(5), None], true) && !roster.served(&create, &[None], false));
    assert!(!View::Roster { act: 1, lobby: true }.served(&[], &[Some(1)], false), "the lobby needs its portraits");
    front.screen = Screen::Create;
    assert_eq!(View::of(&front), Some(View::Create));
    assert!(View::Create.served(&create, &[None], false) && !View::Create.served(&[], &[Some(1)], true));
    front.screen = Screen::InGame;
    assert_eq!(View::of(&front), None);
    let mut tcp = Frontend::tcpip(false, 4000);
    tcp.screen = Screen::Select;
    assert_eq!(View::of(&tcp), Some(View::Roster { act: 1, lobby: false }));
}

#[test]
fn a_refresh_cannot_start_or_rearm_without_an_open_and_drained_scene() {
    let mut stage = StageState::new();
    assert!(matches!(stage.start_refresh(), Err(StageRetireError::NotStarted)));
    assert!(stage.finish_refresh(None).is_err());
    stage.slot = Slot::Unverified("failed drain".into());
    assert!(stage.finish_refresh(None).is_err());
    assert!(matches!(stage.slot, Slot::Unverified(_)));
}

#[test]
#[ignore = "requires installed character-select layouts and hero models (D2R_GAME_FILES)"]
fn installed_replacement_opens_only_the_shown_act() {
    let root = d2r_assets::gamefiles::require().mirror();
    let mut front = Frontend::default();
    publish(&mut front, vec![look("Hero", Some(4)), look("Other", Some(2))]);
    let (live, worn) = live_roster(&front.looks);
    assert!(worn.iter().all(Vec::is_empty));
    let view = View::Roster { act: 5, lobby: true };
    let (specs, shots) = view.specs(root, &live, &worn).unwrap();
    let acts: Vec<_> = specs.iter().map(|spec| spec.act).collect();
    assert_eq!(acts, [Some(5), None], "the act of the other hero stays closed");
    assert!(view.served(&shots, &acts, true));
    let (stage, hero) = select_shot(front.select_stage_input(), &shots, &acts).unwrap();
    let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
    let menu = stage3d::select_stage(&Tree::load(&assets, character_select::MENU_FILE).unwrap()).unwrap();
    let camp = menu.act(5).unwrap();
    assert_eq!(specs[stage].camera.eye, camp.camera.position);
    let placed = &specs[stage].heroes[hero.unwrap()];
    assert_eq!((placed.at, placed.yaw_degrees), (camp.position, camp.yaw_degrees));
    assert!(placed.hero.class.name.eq_ignore_ascii_case(CLASSES[1]));
}

#[test]
fn confirmed_rows_stay_aligned_across_class_filtering_and_acts() {
    let mut invalid = look("Invalid", None);
    invalid.class = u8::MAX;
    invalid.appearance[5] = 0x35;
    invalid.worn = vec![("oba".into(), "rarm".into())];
    let mut blank = look("Blank", Some(3));
    blank.worn = invalid.worn.clone();
    let mut trophy = look("Hero", Some(1));
    trophy.class = 2;
    trophy.appearance[10] = 0x60;
    trophy.worn = vec![("nea".into(), "larm".into())];
    let cold = look("Cold", None);
    let rows = [blank, invalid, trophy.clone(), cold];
    let (live, worn) = live_roster(&rows);
    assert_eq!(
        live.iter().map(|l| (l.0.as_str(), l.5)).collect::<Vec<_>>(),
        [("Blank", 3), ("Hero", 1), ("Cold", 0)]
    );
    assert!(live.iter().all(|l| l.4.is_empty()));
    assert_eq!(worn, [vec![], trophy.worn.clone(), vec![]]);
    let opened = roster(&rows);
    assert!(roster_matches(&rows, &opened));
    assert_eq!(late_inputs(opened.get(1)).1, trophy.worn.as_slice());
    let (missing, empty) = late_inputs(None);
    assert!(missing.is_none() && empty.is_empty());
}

#[test]
fn same_byte_worn_changes_invalidate_both_own_previews() {
    let mut row = look("Hero", None);
    row.appearance[5] = 0x35;
    row.worn = vec![("oba".into(), "rarm".into())];
    let opened = roster(std::slice::from_ref(&row));
    for next in [vec![("ob4".into(), "rarm".into())], vec![], opened[0].worn.clone()] {
        row.worn = next;
        let current = roster(std::slice::from_ref(&row));
        let same = row.worn == opened[0].worn;
        assert_eq!(roster_matches(std::slice::from_ref(&row), &opened), same);
        assert_eq!(was_prebuilt(&current[0], &opened), same);
        let (look, worn) = late_inputs(current.first());
        assert_eq!(look, Some(opened[0].look));
        assert_eq!(worn, row.worn.as_slice());
    }
    row.class = 2;
    assert!(!was_prebuilt(&roster(&[row])[0], &opened));
}
