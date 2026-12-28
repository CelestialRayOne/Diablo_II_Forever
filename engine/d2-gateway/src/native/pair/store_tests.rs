//! Exercise the wire argument order and durable transaction sets through Engine.
use super::*;
use crate::native::{Backend, Engine, pg};
use d2_save::save_header::MAGIC;

const FIRST: &[u8] = b"\0\xff\r\n";
const SECOND: &[u8] = b"\xff\0\n";
const GROUP: &[u8] = b"realmd:soj:4";
const ID: &[u8] = b"id:00000000000000000000000000000001";

fn image(name: &str, level: u8) -> Bytes {
    let mut blank = vec![0; 403 + 298 + 80 + 52];
    blank[..4].copy_from_slice(&MAGIC);
    blank[4..8].copy_from_slice(&105u32.to_le_bytes());
    blank[403..407].copy_from_slice(b"Woo!");
    blank[701..703].copy_from_slice(b"WS");
    blank[781..783].copy_from_slice(&[1, 119]);
    let mut head = D2rHead::read(&mut Reader::new(&blank), &Params {}).unwrap();
    let HeaderLadder::LadderV104(ladder) = &mut head.header.ladder else {
        panic!()
    };
    ladder.game_version = game_version::WARLOCK;
    head.header.preview_name[..name.len()].copy_from_slice(name.as_bytes());
    head.header.status = (char_flags::HARDCORE | char_flags::LADDER) as u8;
    head.header.level = level;
    head.trailing = b"gf\0".to_vec();
    head.header.size = head.encode().len() as u32;
    head.header.checksum = checksum(&head.encode());
    head.encode()
}

fn run(engine: &mut Engine, args: &[&[u8]]) -> Reply {
    let cmd: Vec<_> = args.iter().map(|arg| arg.to_vec()).collect();
    engine.execute(&cmd).unwrap()
}

fn save(name: &str, cv: &str, level: u8, sv: &str, before: &[u8], after: &[u8]) -> Vec<Bytes> {
    let mut cmd = vec![
        b"D2PAIR.SAVE1".to_vec(),
        format!("realmd:char:Alice:{name}").into_bytes(),
        format!("realmd:charver:Alice/{name}").into_bytes(),
        b"realmd:chars:Alice".to_vec(),
        b"realmd:dirty".to_vec(),
        b"realmd:stash:alice:hcl".to_vec(),
        b"realmd:stashver:alice:hcl".to_vec(),
        cv.as_bytes().to_vec(),
        name.as_bytes().to_vec(),
        format!("Alice/{name}").into_bytes(),
        sv.as_bytes().to_vec(),
    ];
    cmd.extend([
        image(name, level + 1),
        image(name, level),
        after.to_vec(),
        before.to_vec(),
    ]);
    cmd
}

fn sale(mut cmd: Vec<Bytes>) -> Vec<Bytes> {
    cmd[0] = b"D2PAIR.SOJ1".to_vec();
    cmd.extend([GROUP, ID, b"2", b"3"].map(<[u8]>::to_vec));
    cmd
}

fn load(cmd: &[Bytes]) -> Vec<Bytes> {
    let mut request = vec![b"D2PAIR.LOAD1".to_vec()];
    request.extend([2usize, 1, 6, 5].map(|i| cmd[i].clone()));
    request
}

fn bulk(data: &[u8]) -> Reply {
    Reply::Bulk(data.to_vec())
}

fn saved(cv: &[u8], sv: &[u8]) -> Reply {
    Reply::Array(vec![bulk(cv), bulk(sv)])
}

fn check_pair(
    engine: &mut Engine,
    cmd: &[Bytes],
    cv: &[u8],
    data: &[u8],
    sv: &[u8],
    stash: &[u8],
) {
    assert_eq!(
        engine.execute(&load(cmd)),
        Ok(Reply::Array(vec![bulk(cv), bulk(data), bulk(sv), bulk(stash)]))
    );
}

fn check_ledger(engine: &mut Engine) {
    assert_eq!(
        run(engine, &[b"HMGET", GROUP, b"head", b"cycle", b"1", b"2"]),
        Reply::Array(vec![bulk(b"1:0"), bulk(b"2:3"), bulk(b"0"), Reply::Nil])
    );
}

fn exercise(open: impl Fn() -> Engine) {
    let iris = save("Iris", "37", 7, "0", b"", FIRST);
    let lily = sale(save("Lily", "5", 12, "1", FIRST, SECOND));
    let mut engine = open();
    for cmd in [&iris, &lily] {
        assert_eq!(run(&mut engine, &[b"SET", &cmd[1], &cmd[12]]), Reply::Ok);
        assert_eq!(run(&mut engine, &[b"SET", &cmd[2], &cmd[7]]), Reply::Ok);
    }
    assert_eq!(
        engine.execute(&load(&iris)),
        Ok(Reply::Array(vec![
            bulk(b"37"),
            bulk(&iris[12]),
            Reply::Nil,
            Reply::Nil
        ]))
    );
    assert_eq!(engine.execute(&iris), Ok(saved(b"38", b"1")));
    drop(engine);

    let mut engine = open();
    check_pair(&mut engine, &iris, b"38", &iris[11], b"1", FIRST);
    check_pair(&mut engine, &lily, b"5", &lily[12], b"1", FIRST);
    assert_eq!(engine.execute(&iris), Ok(saved(b"38", b"1")));
    for suffix in ["bob:hcl", "alice:sc"] {
        let mut wrong = save("Iris", "38", 8, "0", b"", FIRST);
        wrong[5] = format!("realmd:stash:{suffix}").into_bytes();
        wrong[6] = format!("realmd:stashver:{suffix}").into_bytes();
        assert_eq!(engine.execute(&load(&wrong)), Err(BAD_KEYS));
        assert_eq!(engine.execute(&wrong), Err(BAD_KEYS));
        assert_eq!(
            run(&mut engine, &[b"MGET", &wrong[6], &wrong[5]]),
            Reply::Array(vec![Reply::Nil; 2])
        );
    }

    // Both characters read stash 1. Lily commits first. Iris's character
    // remains current, so only the stash fence can reject her pending save.
    let pending = save("Iris", "38", 8, "1", FIRST, b"lost");
    let mut invalid = lily.clone();
    invalid[17] = b"0".to_vec();
    assert_eq!(engine.execute(&invalid), Err("invalid sale weight"));
    assert_eq!(run(&mut engine, &[b"HGET", GROUP, b"head"]), Reply::Nil);
    assert_eq!(engine.execute(&lily), Ok(saved(b"6", b"2")));
    drop(engine);

    let mut engine = open();
    check_pair(&mut engine, &iris, b"38", &iris[11], b"2", SECOND);
    check_pair(&mut engine, &lily, b"6", &lily[11], b"2", SECOND);
    check_ledger(&mut engine);
    assert_eq!(engine.execute(&pending), Ok(Reply::Nil));
    assert_eq!(engine.execute(&iris), Ok(Reply::Nil));
    let old_char = save("Iris", "37", 8, "2", SECOND, b"lost");
    assert_eq!(engine.execute(&old_char), Ok(Reply::Nil));
    let mut stale = sale(pending);
    stale[16] = b"id:stale".to_vec();
    stale[17] = b"0".to_vec();
    // A stale request must stop before sale validation or receipt creation.
    assert_eq!(engine.execute(&stale), Ok(Reply::Nil));
    stale[17] = b"2".to_vec();
    assert_eq!(engine.execute(&stale), Ok(Reply::Nil));
    assert_eq!(run(&mut engine, &[b"HGET", GROUP, &stale[16]]), Reply::Nil);

    assert_eq!(engine.execute(&lily), Ok(saved(b"6", b"2")));
    for slot in [14, 16, 18] {
        let mut changed = lily.clone();
        changed[slot].push(b'1');
        assert_eq!(engine.execute(&changed), Ok(Reply::Nil));
    }
    // A fresh transition cannot spend Lily's receipt again.
    let duplicate = sale(save("Iris", "38", 8, "2", SECOND, b"duplicate"));
    assert_eq!(engine.execute(&duplicate), Ok(Reply::Nil));
    drop(engine);

    let mut engine = open();
    check_pair(&mut engine, &iris, b"38", &iris[11], b"2", SECOND);
    check_pair(&mut engine, &lily, b"6", &lily[11], b"2", SECOND);
    check_ledger(&mut engine);
    for cmd in [&iris, &lily] {
        for (key, member) in [(3, 8), (4, 9)] {
            assert_eq!(
                run(&mut engine, &[b"SISMEMBER", &cmd[key], &cmd[member]]),
                Reply::Int(1)
            );
        }
    }
}

/// Two traders of different accounts, after their characters and their first stashes are stored.
fn traders(engine: &mut Engine) -> [Vec<Bytes>; 2] {
    let bobs = |cmd: Vec<Bytes>| -> Vec<Bytes> {
        cmd.into_iter()
            .enumerate()
            .map(|(at, arg)| match String::from_utf8(arg.clone()) {
                Ok(text) if (1..10).contains(&at) => {
                    text.replace("Alice", "Bob").replace("alice", "bob").into_bytes()
                }
                _ => arg,
            })
            .collect()
    };
    for seed in [save("Iris", "1", 7, "0", b"", FIRST), bobs(save("Lily", "1", 12, "0", b"", FIRST))] {
        assert_eq!(run(engine, &[b"SET", &seed[1], &seed[12]]), Reply::Ok);
        assert_eq!(run(engine, &[b"SET", &seed[2], &seed[7]]), Reply::Ok);
        assert_eq!(engine.execute(&seed), Ok(saved(b"2", b"1")));
    }
    [save("Iris", "2", 8, "1", FIRST, SECOND), bobs(save("Lily", "2", 13, "1", FIRST, SECOND))]
}

fn check_traders(engine: &mut Engine, trade: &[Vec<Bytes>], done: bool) {
    let (rev, image, stash) = if done { (b"3", 11, 13) } else { (b"2", 12, 14) };
    let stash_rev = if done { b"2" } else { b"1" };
    for cmd in trade {
        check_pair(engine, cmd, rev, &cmd[image], stash_rev, &cmd[stash]);
    }
}

#[test]
fn a_trade_is_stored_for_both_players_or_for_neither() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("realm.redb");
    let open = || Engine::open(Backend::Local(path.clone()), Namespace::Native34).unwrap();
    let mut engine = open();
    let trade = traders(&mut engine);
    // Whichever of the two is stale or malformed, the other is not stored either.
    for at in 0..2 {
        for (slot, wrong) in [(7, b"9".to_vec()), (12, trade[at][11].clone()), (13, vec![])] {
            let mut bad = trade.clone();
            bad[at][slot] = wrong;
            assert!(matches!(engine.execute_group(&bad), Ok(Reply::Nil) | Err(_)));
            check_traders(&mut engine, &trade, false);
        }
    }
    drop(engine);
    let mut engine = open();
    check_traders(&mut engine, &trade, false);
    let both = Ok(Reply::Array(vec![saved(b"3", b"2"); 2]));
    assert_eq!(engine.execute_group(&trade), both);
    // The same request after a lost reply.
    assert_eq!(engine.execute_group(&trade), both);
    drop(engine);
    check_traders(&mut open(), &trade, true);
}

#[test]
fn only_saves_form_a_group() {
    let mut engine = Engine::memory();
    let set = vec![b"SET".to_vec(), b"realmd:char:a:b".to_vec(), vec![0; 48]];
    assert!(engine.execute_group(&[set.clone(), set.clone()]).is_err());
    assert_eq!(run(&mut engine, &[b"GET", &set[1]]), Reply::Nil);
}

#[test]
fn a_trade_cut_off_at_any_step_changes_nothing() {
    use crate::native::{Namespace, listener::Service};
    use std::{io::{Read, Write}, net::TcpStream};
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::open(Backend::Local(dir.path().join("realm.redb")), Namespace::Native34).unwrap();
    let trade = traders(&mut engine);
    let service = Service::start("127.0.0.1:0".parse().unwrap(), engine).unwrap();
    let encode = |cmd: &[Bytes]| {
        let mut out = format!("*{}\r\n", cmd.len()).into_bytes();
        for arg in cmd {
            out.extend(format!("${}\r\n", arg.len()).bytes());
            out.extend(arg);
            out.extend(b"\r\n");
        }
        out
    };
    let ask = |request: &[u8]| {
        let mut stream = TcpStream::connect(service.address()).unwrap();
        stream.write_all(request).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = Vec::new();
        let _ = stream.read_to_end(&mut reply);
        reply
    };
    let parts = [
        encode(&[b"D2GROUP.SAVE1".to_vec(), b"2".to_vec()]),
        encode(&trade[0]),
        encode(&trade[1]),
    ];
    let request = parts.concat();
    let first_two = parts[0].len() + parts[1].len();
    // Every place near a boundary, and a spread of the ones between.
    let cuts = (0..request.len()).filter(|&at| at % 97 == 0 || at.abs_diff(first_two) < 8 || at + 8 > request.len());
    let old: Vec<_> = trade.iter().map(|cmd| ask(&encode(&load(cmd)))).collect();
    for cut in cuts {
        ask(&request[..cut]);
        for (cmd, old) in trade.iter().zip(&old) {
            assert_eq!(&ask(&encode(&load(cmd))), old, "cut at {cut}");
        }
    }
    assert!(ask(&request).starts_with(b"*2\r\n*2\r\n"));
    for (cmd, old) in trade.iter().zip(&old) {
        assert_ne!(&ask(&encode(&load(cmd))), old);
    }
}

#[test]
fn redb_shared_stash_and_paired_sale_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("realm.redb");
    exercise(|| Engine::open(Backend::Local(path.clone()), Namespace::Native34).unwrap());
}

#[test]
#[ignore = "requires a disposable loopback D2_GATEWAY_TEST_PG_PORT with CREATEDB"]
fn postgres_shared_stash_and_paired_sale_reopen() {
    let fixture = pg::Fixture::new();
    exercise(|| Engine::open(Backend::Postgres(fixture.config()), Namespace::Native34).unwrap());
}

#[test]
#[ignore = "requires a disposable loopback D2_GATEWAY_TEST_PG_PORT with CREATEDB"]
fn postgres_concurrent_shared_stash_retry_and_reopen() {
    let fixture = pg::Fixture::new();
    let open = || Engine::open(Backend::Postgres(fixture.config()), Namespace::Native34).unwrap();
    let mut a = open();
    // Each hero changes one distinct byte of the same opaque stash.
    let iris = save("Iris", "37", 7, "1", b"00xy", b"10xy");
    let lily = save("Lily", "5", 12, "1", b"00xy", b"01xy");
    let seed = save("Rose", "1", 1, "0", b"", b"00xy");
    for cmd in [&seed, &iris, &lily] {
        assert_eq!(run(&mut a, &[b"SET", &cmd[1], &cmd[12]]), Reply::Ok);
        assert_eq!(run(&mut a, &[b"SET", &cmd[2], &cmd[7]]), Reply::Ok);
    }
    // Only the paired transaction may initialize stash records. Use a third
    // hero so both contestants start with clean membership and dirty indexes.
    assert_eq!(a.execute(&seed), Ok(saved(b"2", b"1")));
    let mut b = open();
    check_pair(&mut a, &iris, b"37", &iris[12], b"1", b"00xy");
    check_pair(&mut b, &lily, b"5", &lily[12], b"1", b"00xy");

    let start = std::sync::Barrier::new(2);
    let replies = std::thread::scope(|scope| {
        let left = scope.spawn(|| {
            start.wait();
            a.execute(&iris)
        });
        start.wait();
        let right = b.execute(&lily);
        (left.join().unwrap(), right)
    });
    let (winner, loser, win_cv, retry_cv, slot) = match replies {
        (Ok(r), Ok(Reply::Nil)) if r == saved(b"38", b"2") => {
            (&iris, &lily, b"38".as_slice(), b"6".as_slice(), 1)
        }
        (Ok(Reply::Nil), Ok(r)) if r == saved(b"6", b"2") => {
            (&lily, &iris, b"6".as_slice(), b"38".as_slice(), 0)
        }
        other => panic!("expected exactly one committed pair, got {other:?}"),
    };
    drop((a, b));

    let mut engine = open();
    check_pair(&mut engine, winner, win_cv, &winner[11], b"2", &winner[13]);
    for (cmd, present) in [(winner, 1), (loser, 0)] {
        for (key, member) in [(3, 8), (4, 9)] {
            assert_eq!(
                run(&mut engine, &[b"SISMEMBER", &cmd[key], &cmd[member]]),
                Reply::Int(present)
            );
        }
    }

    // Rebase only the losing edit on the durable pair returned by LOAD1.
    let Reply::Array(pair) = engine.execute(&load(loser)).unwrap() else {
        panic!("missing losing pair");
    };
    let [Reply::Bulk(cv), Reply::Bulk(hero), Reply::Bulk(sv), Reply::Bulk(stash)] = pair.as_slice()
    else {
        panic!("incomplete losing pair: {pair:?}");
    };
    assert_eq!((cv, hero), (&loser[7], &loser[12]));
    assert_eq!(sv, b"2");
    assert_eq!(stash, &winner[13]);
    let mut retry = loser.clone();
    retry[7] = cv.clone();
    retry[12] = hero.clone();
    retry[10] = sv.clone();
    retry[14] = stash.clone();
    retry[13] = stash.clone();
    retry[13][slot] = loser[13][slot];
    assert_eq!(engine.execute(&retry), Ok(saved(retry_cv, b"3")));
    drop(engine);

    let mut reopened = open();
    check_pair(&mut reopened, &iris, b"38", &iris[11], b"3", b"11xy");
    check_pair(&mut reopened, &lily, b"6", &lily[11], b"3", b"11xy");
}
