// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Subscribes to the progress that Safari, Chrome and Firefox publish for the
//! Downloads folder. The folder is never listed or read, which would make macOS
//! ask the person for access to it.

use super::published::{Published, Snapshot};
use super::report::Reporter;
use super::start;
use block2::RcBlock;
use capsule_core::PlatformEvent;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSOperationQueue, NSProgress, NSProgressFileOperationKindDownloading,
    NSProgressFileOperationKindKey, NSProgressFileURLKey, NSString, NSURL,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Published values are read this often while there are any.
const SAMPLE: Duration = Duration::from_millis(500);

enum Message {
    Switch(bool),
    /// The numbers are the subscription and the progress.
    Published(u64, u64, Retained<NSProgress>),
    Unpublished(u64, u64, Snapshot),
}

thread_local! {
    /// The token of the subscription, which stays on the main thread.
    static SUBSCRIBER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

pub(super) fn spawn(events: Sender<PlatformEvent>, switched: Receiver<bool>) {
    let (messages, inbox) = channel();
    let forward = messages.clone();
    start("downloads-switch", move || {
        for on in switched {
            if forward.send(Message::Switch(on)).is_err() {
                break;
            }
        }
    });
    start("downloads", move || run(&inbox, &events, &messages));
}

fn run(inbox: &Receiver<Message>, events: &Sender<PlatformEvent>, messages: &Sender<Message>) {
    let mut on = false;
    let mut subscription = 0;
    let mut reporter = Reporter::default();
    let mut published = Published::default();
    let mut proxies: Vec<(u64, Retained<NSProgress>)> = Vec::new();
    let mut sampled = Instant::now();
    let mut held = None;
    loop {
        let sample = (!published.is_empty()).then(|| SAMPLE.saturating_sub(sampled.elapsed()));
        let first = match sample.into_iter().chain(held).min() {
            Some(wait) => match inbox.recv_timeout(wait) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match inbox.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            },
        };
        autoreleasepool(|_| {
            for message in first.into_iter().chain(inbox.try_iter()) {
                match message {
                    Message::Switch(wanted) if wanted != on => {
                        on = wanted;
                        if on {
                            subscription += 1;
                            subscribe(subscription, messages.clone());
                        } else {
                            unsubscribe();
                            published.clear();
                            proxies.clear();
                        }
                    }
                    Message::Switch(_) => {}
                    Message::Published(of, key, progress) if on && of == subscription => {
                        published.add(key, read(&progress));
                        proxies.push((key, progress));
                    }
                    Message::Unpublished(of, key, last) if on && of == subscription => {
                        proxies.retain(|(k, _)| *k != key);
                        if let Some(done) = published.remove(key, &last) {
                            reporter.finished(done);
                        }
                    }
                    // Left over from a subscription that was given up.
                    Message::Published(..) | Message::Unpublished(..) => {}
                }
            }
            if sampled.elapsed() >= SAMPLE {
                sampled = Instant::now();
                for (key, progress) in &proxies {
                    if let Some(done) = published.update(*key, read(progress), sampled) {
                        reporter.finished(done);
                    }
                }
            }
        });
        let messages = if on {
            let (messages, wait) = reporter.flush(Instant::now(), published.running());
            held = wait;
            messages
        } else {
            held = None;
            reporter.off().into_iter().collect()
        };
        for message in messages {
            if events.send(message).is_err() {
                unsubscribe();
                return;
            }
        }
    }
}

/// Runs `work` on the main thread, where the handlers are called too.
fn on_main(work: impl Fn() + Send + 'static) {
    let work = RcBlock::new(work);
    // SAFETY: the block owns only what may be sent to another thread.
    unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&work) };
}

fn subscribe(subscription: u64, messages: Sender<Message>) {
    let Some(home) = std::env::var_os("HOME") else {
        log::warn!("downloads are not shown: there is no home folder");
        return;
    };
    let folder = PathBuf::from(home).join("Downloads");
    let Some(folder) = folder.to_str().map(str::to_string) else {
        log::warn!("downloads are not shown: the home folder's name is not text");
        return;
    };
    on_main(move || {
        // Saying that it is a folder keeps the URL from looking at it.
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&folder), true);
        let handler = publishing_handler(subscription, messages.clone());
        // SAFETY: the block has the type the method wants, and is copied by it.
        let token = unsafe {
            NSProgress::addSubscriberForFileURL_withPublishingHandler(
                &url,
                RcBlock::as_ptr(&handler),
            )
        };
        SUBSCRIBER.set(Some(token));
    });
}

fn unsubscribe() {
    on_main(|| {
        if let Some(token) = SUBSCRIBER.take() {
            // SAFETY: the token the subscription returned, removed once.
            unsafe { NSProgress::removeSubscriber(&token) };
        }
    });
}

type Publishing = RcBlock<dyn Fn(NonNull<NSProgress>) -> *mut block2::DynBlock<dyn Fn()>>;

fn publishing_handler(subscription: u64, messages: Sender<Message>) -> Publishing {
    static KEYS: AtomicU64 = AtomicU64::new(1);
    RcBlock::new(move |progress: NonNull<NSProgress>| {
        // SAFETY: a live progress is passed in, and retaining it keeps it so.
        let Some(progress) = (unsafe { Retained::retain(progress.as_ptr()) }) else {
            return std::ptr::null_mut();
        };
        let key = KEYS.fetch_add(1, Ordering::Relaxed);
        let _ = messages.send(Message::Published(subscription, key, progress.clone()));
        let messages = messages.clone();
        let unpublished = RcBlock::new(move || {
            let last = autoreleasepool(|_| read(&progress));
            let _ = messages.send(Message::Unpublished(subscription, key, last));
        });
        // The caller does not own the block it gets, so it is autoreleased.
        // SAFETY: a block is an object, and `into_raw` hands over one reference.
        let block =
            unsafe { Retained::from_raw(RcBlock::into_raw(unpublished).cast::<AnyObject>()) };
        block.map_or(std::ptr::null_mut(), |block| {
            Retained::autorelease_return(block).cast()
        })
    })
}

/// The file and the kind of operation come from the user info: a subscriber's
/// copy does not always answer for them through its own properties.
fn read(progress: &NSProgress) -> Snapshot {
    let info = progress.userInfo();
    // SAFETY: Foundation's constant keys and value, which live for the program.
    let (url_key, kind_key, downloading) = unsafe {
        (
            NSProgressFileURLKey,
            NSProgressFileOperationKindKey,
            NSProgressFileOperationKindDownloading,
        )
    };
    let path = info
        .objectForKey(url_key)
        .and_then(|url| url.downcast::<NSURL>().ok())
        .and_then(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()));
    let downloading = info
        .objectForKey(kind_key)
        .and_then(|kind| kind.downcast::<NSString>().ok())
        .is_some_and(|kind| *kind == *downloading);
    Snapshot {
        path,
        downloading,
        completed: progress.completedUnitCount(),
        total: progress.totalUnitCount(),
        cancelled: progress.isCancelled(),
    }
}
