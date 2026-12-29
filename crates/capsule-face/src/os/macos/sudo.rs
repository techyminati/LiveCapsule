// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! The socket where the PAM module asks on behalf of `sudo`, and installing
//! that module. It never decides anything: the engine does.

mod setup;
pub use setup::{install, installed, remove, CANCELED};

use crate::{
    engine::{Sudo, SudoCaller, SudoRequest},
    vault::Secret,
};
use std::{
    fs,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Next to the app's settings, where the module looks for it.
const SOCKET: &str = "sudo.sock";
const HELLO: &[u8] = b"LCS1\n";
/// The module cuts `sudo`'s arguments to this.
const ARGV_LIMIT: usize = 1024;
const REQUEST_LIMIT: usize = 4096;
const REQUEST_TIME: Duration = Duration::from_secs(2);
const WRITE_TIME: Duration = Duration::from_secs(1);
/// The characters of a command that are shown.
const SHOWN: usize = 200;

type Asked = Box<dyn Fn(SudoRequest) + Send>;
/// Whether the other end may be heard at all.
type Peer = Arc<dyn Fn(&UnixStream) -> bool + Send + Sync>;

pub(crate) struct Server {
    path: PathBuf,
    peer: Peer,
    asked: Arc<Mutex<Option<Asked>>>,
    running: Mutex<Option<Running>>,
}

struct Running {
    stop: Arc<AtomicBool>,
    /// Writing to it wakes the thread.
    wake: UnixStream,
}

impl Server {
    /// `faces` is the folder of the faces, inside the app's own.
    pub(crate) fn new(faces: &Path) -> Self {
        let app = faces.parent().unwrap_or(faces);
        Self::with(app.join(SOCKET), Arc::new(is_sudo))
    }

    fn with(path: PathBuf, peer: Peer) -> Self {
        Self {
            path,
            peer,
            asked: Arc::default(),
            running: Mutex::default(),
        }
    }

    fn start(&self) -> io::Result<Running> {
        let listener = bind(&self.path)?;
        let (wake, woken) = UnixStream::pair()?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, peer, asked) = (stop.clone(), self.peer.clone(), self.asked.clone());
        thread::Builder::new()
            .name("face-sudo".into())
            .spawn(move || serve(&listener, &woken, &stopped, &peer, &asked))?;
        Ok(Running { stop, wake })
    }
}

impl Sudo for Server {
    fn watch(&self, asked: Asked) {
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = Some(asked);
    }

    fn listen(&self, on: bool) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        match (on, running.as_mut()) {
            (true, None) => match self.start() {
                Ok(started) => *running = Some(started),
                Err(e) => log::warn!("face unlock cannot listen for sudo: {e}"),
            },
            (false, Some(_)) => {
                if let Some(mut was) = running.take() {
                    was.stop.store(true, Ordering::SeqCst);
                    let _ = was.wake.write_all(&[0]);
                    // Here, not on its thread, which could remove a newer one.
                    remove_stale(&self.path);
                }
            }
            _ => {}
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.listen(false);
    }
}

/// Removes what a run before left behind, if it is a socket of this user.
fn remove_stale(path: &Path) {
    let ours = fs::symlink_metadata(path).is_ok_and(|m| {
        // SAFETY: cannot fail.
        m.file_type().is_socket() && m.uid() == unsafe { libc::getuid() }
    });
    if ours {
        if let Err(e) = fs::remove_file(path) {
            log::warn!("face unlock: the sudo socket stays behind: {e}");
        }
    }
}

/// By hand, as the mode has to be right before anyone can connect.
fn bind(path: &Path) -> io::Result<UnixListener> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    remove_stale(path);
    // SAFETY: an all-zero `sockaddr_un` is a valid one.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let bytes = path.as_os_str().as_bytes();
    // The last byte stays zero.
    if bytes.len() >= address.sun_path.len() {
        return Err(io::Error::other("the path of the socket is too long"));
    }
    for (to, from) in address.sun_path.iter_mut().zip(bytes) {
        *to = *from as libc::c_char;
    }
    // SAFETY: makes a new descriptor, which is owned right below.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: just made, and nobody else has it.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let length = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    // SAFETY: an open descriptor, and an address of the length given.
    let bound = unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::bind(fd, std::ptr::from_ref(&address).cast(), length)
    };
    if bound != 0 {
        return Err(io::Error::last_os_error());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    // SAFETY: a bound descriptor.
    if unsafe { libc::listen(fd, 4) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let listener = UnixListener::from(socket);
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// What `poll` says about `fd`, waiting at most `time`, or for ever.
fn poll(fds: &mut [libc::pollfd], time: Option<Duration>) -> bool {
    let millis = time.map_or(-1, |t| t.as_millis().min(60_000) as libc::c_int);
    // SAFETY: the pointer and the length are those of one slice.
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) > 0 }
}

fn wants(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

fn serve(
    listener: &UnixListener,
    woken: &UnixStream,
    stop: &AtomicBool,
    peer: &Peer,
    asked: &Mutex<Option<Asked>>,
) {
    // Set while a request is with the engine.
    let busy = Arc::new(AtomicBool::new(false));
    loop {
        let mut fds = [
            wants(listener.as_raw_fd(), libc::POLLIN),
            wants(woken.as_raw_fd(), libc::POLLIN),
        ];
        poll(&mut fds, None);
        // Also when the other end of `woken` is gone.
        if stop.load(Ordering::SeqCst) || fds[1].revents != 0 {
            return;
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) => {
                if e.kind() != io::ErrorKind::WouldBlock {
                    log::warn!("face unlock: sudo could not be heard: {e}");
                    thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };
        if busy.load(Ordering::SeqCst) || !peer(&stream) {
            continue;
        }
        let Some(command) = prepare(&stream).ok().and_then(|()| read(&stream)) else {
            continue;
        };
        busy.store(true, Ordering::SeqCst);
        let caller = Box::new(Caller {
            stream,
            busy: busy.clone(),
        });
        let asked = asked.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(asked) = asked.as_ref() {
            asked(SudoRequest { command, caller });
        }
    }
}

/// Set up at once: macOS refuses options on a socket the peer has left.
fn prepare(stream: &UnixStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(WRITE_TIME))?;
    let on: libc::c_int = 1;
    // SAFETY: an open socket, and an int of the size given.
    let set = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            std::ptr::from_ref(&on).cast(),
            std::mem::size_of_val(&on) as libc::socklen_t,
        )
    };
    match set {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Reads a whole request, and gives the command to show. `None` for anything
/// else.
fn read(mut stream: &UnixStream) -> Option<String> {
    let deadline = Instant::now() + REQUEST_TIME;
    let mut request = Vec::new();
    let mut chunk = [0; 512];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        if !poll(&mut [wants(stream.as_raw_fd(), libc::POLLIN)], Some(left)) {
            return None;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => request.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
        if request.len() > REQUEST_LIMIT {
            return None;
        }
    }
    parse(&request)
}

fn parse(request: &[u8]) -> Option<String> {
    let argv = request.strip_prefix(HELLO)?;
    let truncated = argv.len() >= ARGV_LIMIT;
    let argv = argv.strip_suffix(&[0]).unwrap_or(argv);
    if argv.is_empty() {
        return None;
    }
    let argv: Vec<_> = argv
        .split(|b| *b == 0)
        .map(String::from_utf8_lossy)
        .collect();
    let argv: Vec<&str> = argv.iter().map(AsRef::as_ref).collect();
    Some(display(&argv, truncated))
}

struct Caller {
    stream: UnixStream,
    busy: Arc<AtomicBool>,
}

impl SudoCaller for Caller {
    fn gone(&self) -> bool {
        // The module has shut its sending side down, so reading says nothing.
        // Asking about writing reports a hang-up only once it has closed.
        let mut fds = [wants(self.stream.as_raw_fd(), libc::POLLOUT)];
        poll(&mut fds, Some(Duration::ZERO));
        fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
    }

    fn allow(self: Box<Self>, password: &Secret) {
        let bytes = password.bytes();
        let Ok(length) = u16::try_from(bytes.len()) else {
            return log::warn!("face unlock: the password is too long for sudo");
        };
        // Sized at once, so that no copy is left behind unwiped.
        let mut reply = Zeroizing::new(Vec::with_capacity(2 + bytes.len()));
        reply.extend_from_slice(&length.to_be_bytes());
        reply.extend_from_slice(bytes);
        if let Err(e) = (&self.stream).write_all(&reply) {
            log::warn!("face unlock: sudo did not take the answer: {e}");
        }
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::SeqCst);
    }
}

/// Only Apple's own `sudo`, running as root, is answered.
fn is_sudo(stream: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: an open socket and two places to write to.
    let known = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0;
    known && uid == 0 && peer_program(stream).as_deref() == Some(Path::new("/usr/bin/sudo"))
}

fn peer_program(stream: &UnixStream) -> Option<PathBuf> {
    let mut pid: libc::pid_t = 0;
    let mut length = std::mem::size_of_val(&pid) as libc::socklen_t;
    // SAFETY: an open socket, and a pid of the length given.
    let got = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            std::ptr::from_mut(&mut pid).cast(),
            &mut length,
        )
    };
    if got != 0 {
        return None;
    }
    program_of(pid)
}

fn program_of(pid: libc::pid_t) -> Option<PathBuf> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: a buffer of the length given.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let length = usize::try_from(length).ok().filter(|n| *n > 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&path[..length])))
}

/// `sudo`'s options that take a value, short and long.
const VALUED: &str = "aCcDghpRrTtUu";
const VALUED_LONG: [&str; 13] = [
    "auth-type",
    "chdir",
    "chroot",
    "close-from",
    "command-timeout",
    "group",
    "host",
    "login-class",
    "other-user",
    "prompt",
    "role",
    "type",
    "user",
];
const PLAIN: &str = "ABbEeHiKklNnPSsVv";
const PLAIN_LONG: [(&str, char); 16] = [
    ("askpass", 'A'),
    ("background", 'b'),
    ("bell", 'B'),
    ("edit", 'e'),
    ("list", 'l'),
    ("login", 'i'),
    ("no-update", 'N'),
    ("non-interactive", 'n'),
    ("preserve-env", 'E'),
    ("preserve-groups", 'P'),
    ("remove-timestamp", 'K'),
    ("reset-timestamp", 'k'),
    ("set-home", 'H'),
    ("shell", 's'),
    ("stdin", 'S'),
    ("validate", 'v'),
];

struct Options<'a> {
    flags: String,
    user: Option<&'a str>,
    /// Where the command starts.
    rest: usize,
}

/// `None` for options that are not understood.
fn options<'a>(argv: &[&'a str]) -> Option<Options<'a>> {
    let mut found = Options {
        flags: String::new(),
        user: None,
        rest: 1,
    };
    while let Some(&arg) = argv.get(found.rest) {
        if arg == "--" {
            found.rest += 1;
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            if VALUED_LONG.contains(&name) {
                let value = match value {
                    Some(value) => value,
                    None => {
                        found.rest += 1;
                        argv.get(found.rest)?
                    }
                };
                if name == "user" {
                    found.user = Some(value);
                }
            } else {
                let (_, short) = PLAIN_LONG.iter().find(|(long, _)| *long == name)?;
                found.flags.push(*short);
            }
        } else if let Some(short) = arg.strip_prefix('-').filter(|s| !s.is_empty()) {
            for (at, flag) in short.char_indices() {
                if VALUED.contains(flag) {
                    let mut value = &short[at + flag.len_utf8()..];
                    if value.is_empty() {
                        found.rest += 1;
                        value = argv.get(found.rest)?;
                    }
                    if flag == 'u' {
                        found.user = Some(value);
                    }
                    break;
                }
                if !PLAIN.contains(flag) && flag != 'l' {
                    return None;
                }
                found.flags.push(flag);
            }
        } else {
            break;
        }
        found.rest += 1;
    }
    Some(found)
}

/// The command on one line, such that it cannot pass for another one. What is
/// not understood is shown whole.
fn display(argv: &[&str], truncated: bool) -> String {
    let join = |words: &[&str]| {
        let words: Vec<&str> = words
            .iter()
            .map(|w| if w.is_empty() { "''" } else { w })
            .collect();
        words.join(" ")
    };
    let program = argv.first().map(|p| p.rsplit('/').next().unwrap_or(p));
    let edits = program == Some("sudoedit");
    let text = match options(argv) {
        None => join(argv),
        Some(found) => {
            let command = argv.get(found.rest..).unwrap_or_default();
            let has = |flag| found.flags.contains(flag);
            if has('l') {
                join(argv)
            } else if command.is_empty() {
                let shell = has('s') || has('i');
                match found.user.filter(|u| *u != "root" && *u != "#0") {
                    _ if truncated => "a command too long to show".into(),
                    Some(user) if shell => format!("a shell as {user}"),
                    None if shell => "a root shell".into(),
                    _ if has('v') => "staying signed in to sudo".into(),
                    _ => join(argv),
                }
            } else if edits || has('e') {
                format!("sudoedit {}", join(command))
            } else {
                join(command)
            }
        }
    };
    let mut text: String = text.chars().map(visible).collect();
    if text.chars().count() > SHOWN || truncated && text.chars().count() == SHOWN {
        text = text.chars().take(SHOWN - 1).collect();
        text.push('…');
    } else if truncated {
        text.push('…');
    }
    text
}

/// Control characters, and characters that reorder or hide the text around
/// them, become something that can be seen.
fn visible(c: char) -> char {
    match c {
        '\0'..='\x1f' => char::from_u32(0x2400 + u32::from(c)).unwrap_or('\u{fffd}'),
        '\x7f' => '\u{2421}',
        c if c.is_control() || c != ' ' && c.is_whitespace() => '\u{fffd}',
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{2800}'
        | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}' => '\u{fffd}',
        c => c,
    }
}

#[cfg(test)]
mod tests;
