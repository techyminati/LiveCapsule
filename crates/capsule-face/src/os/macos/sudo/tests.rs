// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Real sockets in a temporary folder, with a stand-in for the peer check.

use super::*;
use std::{
    net::Shutdown,
    sync::{
        atomic::AtomicUsize,
        mpsc::{self, Receiver},
    },
};

struct Rig {
    server: Server,
    asked: Receiver<SudoRequest>,
    folder: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.listen(false);
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn folder() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // Short, as a socket's path has to be.
    let path = std::env::temp_dir().join(format!("lcs-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    path
}

impl Rig {
    fn new(welcome: bool) -> Self {
        let folder = folder();
        let server = Server::with(folder.join("app").join(SOCKET), Arc::new(move |_| welcome));
        let (send, asked) = mpsc::channel();
        server.watch(Box::new(move |request| {
            let _ = send.send(request);
        }));
        server.listen(true);
        Self {
            server,
            asked,
            folder,
        }
    }

    fn send(&self, bytes: &[u8]) -> UnixStream {
        let mut client = UnixStream::connect(&self.server.path).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        // The server may have closed already.
        let _ = client.write_all(bytes);
        let _ = client.shutdown(Shutdown::Write);
        client
    }

    fn request(&self) -> SudoRequest {
        self.asked.recv_timeout(Duration::from_secs(5)).unwrap()
    }
}

fn answer(mut client: UnixStream) -> Vec<u8> {
    let mut reply = Vec::new();
    let _ = client.read_to_end(&mut reply);
    reply
}

#[test]
fn a_request_is_answered_with_the_length_and_the_password() {
    let rig = Rig::new(true);
    let mode = fs::metadata(&rig.server.path).unwrap().mode();
    assert_eq!(mode & 0o777, 0o600);
    let client = rig.send(b"LCS1\nsudo\0apt\0update");
    let request = rig.request();
    assert_eq!(request.command, "apt update");
    assert!(!request.caller.gone(), "a half closed socket still waits");
    request.caller.allow(&Secret::new(b"secret".to_vec()));
    assert_eq!(answer(client), b"\0\x06secret");
}

#[test]
fn dropping_the_request_says_no() {
    let rig = Rig::new(true);
    let client = rig.send(b"LCS1\nsudo\0ls");
    drop(rig.request());
    assert_eq!(answer(client), b"");
}

#[test]
fn a_hang_up_is_noticed() {
    let rig = Rig::new(true);
    let client = rig.send(b"LCS1\nsudo\0ls");
    let request = rig.request();
    assert!(!request.caller.gone());
    drop(client);
    assert!(request.caller.gone());
    // Writing to it anyway does no harm.
    request.caller.allow(&Secret::new(b"secret".to_vec()));
}

#[test]
fn only_one_is_heard_at_a_time() {
    let rig = Rig::new(true);
    let first = rig.send(b"LCS1\nsudo\0one");
    let request = rig.request();
    assert_eq!(answer(rig.send(b"LCS1\nsudo\0two")), b"");
    assert!(rig.asked.try_recv().is_err());
    drop(request);
    drop(first);
    let _third = rig.send(b"LCS1\nsudo\0three");
    assert_eq!(rig.request().command, "three");
}

#[test]
fn a_stranger_or_nonsense_is_closed() {
    let rig = Rig::new(false);
    assert_eq!(answer(rig.send(b"LCS1\nsudo\0ls")), b"");
    assert!(rig.asked.try_recv().is_err());

    let rig = Rig::new(true);
    let long = [HELLO, &[b'a'; REQUEST_LIMIT]].concat();
    for bad in [&b"LCS2\nsudo\0ls"[..], b"", b"LCS1\n", &long] {
        assert_eq!(answer(rig.send(bad)), b"");
    }
    assert!(rig.asked.try_recv().is_err());
}

#[test]
fn switching_it_off_removes_the_socket_and_on_again_works() {
    let rig = Rig::new(true);
    rig.server.listen(false);
    assert!(!rig.server.path.exists());
    rig.server.listen(true);
    let _client = rig.send(b"LCS1\nsudo\0ls");
    assert_eq!(rig.request().command, "ls");
}

#[test]
fn a_stale_socket_is_replaced_and_a_file_is_left_alone() {
    let folder = folder();
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(SOCKET);
    drop(UnixListener::bind(&path).unwrap());
    assert!(bind(&path).is_ok());

    fs::remove_file(&path).unwrap();
    fs::write(&path, b"mine").unwrap();
    assert!(bind(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_real_check_refuses_this_test() {
    let (a, _b) = UnixStream::pair().unwrap();
    assert!(!is_sudo(&a));
    let me = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert_eq!(peer_program(&a).unwrap().canonicalize().unwrap(), me);
    // Another user's program can be named too, as `sudo` has to be.
    assert_eq!(program_of(1).as_deref(), Some(Path::new("/sbin/launchd")));
}

fn shown(line: &str) -> String {
    let argv: Vec<&str> = line.split(' ').collect();
    display(&argv, false)
}

#[test]
fn sudo_and_its_options_are_left_out() {
    for (line, expected) in [
        ("sudo apt update", "apt update"),
        ("sudo -k apt update", "apt update"),
        ("/usr/bin/sudo -u root ls -l", "ls -l"),
        ("sudo -uroot -E ls", "ls"),
        ("sudo -Eu bob ls", "ls"),
        ("sudo --user=bob --preserve-env=PATH ls", "ls"),
        ("sudo --group wheel -- -x", "-x"),
        ("sudo -s make install", "make install"),
        ("sudo FOO=1 env", "FOO=1 env"),
        ("sudo -i", "a root shell"),
        ("sudo -s", "a root shell"),
        ("sudo -u bob -i", "a shell as bob"),
        ("sudo -v", "staying signed in to sudo"),
        ("sudo -e /etc/hosts", "sudoedit /etc/hosts"),
        ("sudoedit /etc/hosts", "sudoedit /etc/hosts"),
        ("sudo -l", "sudo -l"),
        ("sudo --mystery rm", "sudo --mystery rm"),
        ("sudo -u", "sudo -u"),
    ] {
        assert_eq!(shown(line), expected, "{line}");
    }
}

#[test]
fn a_command_cannot_disguise_itself() {
    assert_eq!(
        display(&["sudo", "echo", "a\nb\r\x1b[2K", ""], false),
        "echo a␊b␍␛[2K ''"
    );
    assert_eq!(
        display(&["sudo", "a\u{202e}b\u{200b}c\u{2028}d\u{a0}e"], false),
        "a\u{fffd}b\u{fffd}c\u{fffd}d\u{fffd}e"
    );
}

#[test]
fn a_long_command_is_seen_to_be_cut() {
    let long = "x".repeat(300);
    let text = display(&["sudo", &long], false);
    assert_eq!(text.chars().count(), SHOWN);
    assert!(text.ends_with('…'));
    assert_eq!(display(&["sudo", "ls"], true), "ls…");
    // The command itself was cut off by the module.
    assert_eq!(
        display(&["sudo", "-s", "-p", &long], true),
        "a command too long to show…"
    );
}

#[test]
fn a_request_that_the_module_cut_is_marked() {
    let words = "y ".repeat(CUT);
    let full = format!("LCS1\nsudo\0-s\0-p\0{words}");
    let cut = &full.as_bytes()[..CUT];
    assert_eq!(parse(cut).as_deref(), Some("a command too long to show…"));
}
