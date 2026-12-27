// SPDX-License-Identifier: LicenseRef-CipherOS-2.0
// © 2019 – 2026 The CipherOS Project. All Rights Reserved.
// Licensed under the CipherOS License 2.0. See the LICENSE file.

//! Tries the Mac parts of the face unlock by hand.
//!
//! WARNING: these turn the camera on, open system dialogs, write to the login
//! keychain under the app's own names, and `unlock` types your password into
//! the lock screen. Run `clear` when you are done, or the app will be asked
//! for permission to read what this example left there.
//!
//! `cargo run -p capsule-face --example face_macos -- <command>`

#[cfg(target_os = "macos")]
mod mac {
    use capsule_face::lock::LockEvent;
    use capsule_face::vault::{Vault, VaultError};
    use capsule_face::{camera, haptic, input_monitoring, lock, vault};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    const PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.techyminati.livecapsule.facetest</string>
<key>CFBundleName</key><string>face_macos</string>
<key>NSCameraUsageDescription</key><string>Tests the face unlock's camera.</string>
<key>NSCameraUseContinuityCameraDeviceType</key><true/>
</dict></plist>"#;

    const fn bytes<const N: usize>(text: &str) -> [u8; N] {
        let mut out = [0; N];
        let mut i = 0;
        while i < N {
            out[i] = text.as_bytes()[i];
            i += 1;
        }
        out
    }

    // A bare binary needs this to be allowed to ask for the camera.
    #[used]
    #[link_section = "__TEXT,__info_plist"]
    static INFO: [u8; PLIST.len()] = bytes(PLIST);

    const HELP: &str = "commands:
  cameras              list the cameras and the camera permission
  camera-ask           ask for the camera
  camera [n]           camera n of the list (default: the system's choice) for 10 s
  lock                 is the screen locked, and is Accessibility allowed
  accessibility-ask    ask for Accessibility
  keys-ask             ask for Input Monitoring
  watch [space]        print lock, sleep, and wake events until Ctrl-C; with `space`,
                       the space bar on the lock screen too
  haptic               one light and one strong tap
  vault                open the vault, seal and unseal a test, close
  password-save        ask for the login password and keep it
  clear                delete the key and the password
  unlock               TYPES YOUR PASSWORD into the lock screen after you lock it";

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let Some(command) = args.first().cloned() else {
            println!("{HELP}");
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        // The work runs beside the main loop, which the notifications and
        // dialogs need.
        std::thread::spawn(move || {
            let code = match run(&command, args.get(1)) {
                Ok(()) => 0,
                Err(why) => {
                    eprintln!("error: {why}");
                    1
                }
            };
            std::process::exit(code);
        });
        app.run();
    }

    fn vault_error(error: VaultError) -> String {
        format!("{error:?}")
    }

    fn open_vault() -> Result<std::sync::Arc<dyn Vault>, String> {
        let vault = vault::system();
        vault.open("test the face unlock").map_err(vault_error)?;
        Ok(vault)
    }

    fn run(command: &str, argument: Option<&String>) -> Result<(), String> {
        let lock = lock::system();
        match command {
            "cameras" => {
                println!("access: {:?}", camera::access());
                for (n, info) in camera::list().iter().enumerate() {
                    println!(
                        "{n}: {} built in: {} id: {}",
                        info.name, info.built_in, info.id
                    );
                }
            }
            "camera-ask" => println!("access: {:?}", camera::ask_for_access()),
            "camera" => {
                let chosen = argument.and_then(|n| n.parse::<usize>().ok());
                let id = chosen.and_then(|n| camera::list().get(n).map(|c| c.id.clone()));
                let asked = Instant::now();
                let camera = camera::open(id.as_deref())?;
                println!("on after {:?}", asked.elapsed());
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_secs(1));
                    match camera.latest() {
                        Some(f) => println!(
                            "frame {} {}x{} {} bytes, {:?} old",
                            f.id,
                            f.width,
                            f.height,
                            f.rgb.len(),
                            f.at.elapsed()
                        ),
                        None => println!("no frame yet"),
                    }
                }
                drop(camera);
                println!("off: the light should go out now");
                std::thread::sleep(Duration::from_secs(3));
            }
            "lock" => println!(
                "locked: {} readiness: {:?} input monitoring: {}",
                lock.is_locked(),
                lock.readiness(),
                input_monitoring::allowed()
            ),
            "accessibility-ask" => lock.set_up()?,
            "keys-ask" => println!("allowed: {}", input_monitoring::ask()),
            "watch" => {
                lock.watch_space(argument.is_some_and(|a| a == "space"));
                let (events, received) = channel();
                lock.watch(events);
                for event in received {
                    println!("{event:?} (screen locked: {})", lock.is_locked());
                }
            }
            "haptic" => {
                haptic(false);
                std::thread::sleep(Duration::from_secs(1));
                haptic(true);
                std::thread::sleep(Duration::from_secs(1));
            }
            "vault" => {
                let vault = open_vault()?;
                let sealed = vault.seal(b"test").map_err(vault_error)?;
                let back = vault.unseal(&sealed).map_err(vault_error)?;
                println!("round trip: {}", back.bytes() == b"test");
                vault.close();
                println!(
                    "after close: {:?}, has password: {}",
                    vault.unseal(&sealed).err(),
                    vault.has_password()
                );
            }
            "password-save" => {
                let vault = open_vault()?;
                match vault.ask_for_password() {
                    Some(password) => {
                        vault.save_password(&password).map_err(vault_error)?;
                        println!("kept: {}", vault.has_password());
                    }
                    None => println!("cancelled"),
                }
            }
            "clear" => vault::system().clear().map_err(vault_error)?,
            "unlock" => {
                let vault = open_vault()?;
                let password = vault.password().map_err(vault_error)?;
                let (events, received) = channel();
                lock.watch(events);
                println!("lock the screen now (Control-Command-Q); typing starts 3 s later");
                for event in received {
                    if event == LockEvent::Locked {
                        std::thread::sleep(Duration::from_secs(3));
                        lock.unlock(Some(&password))?;
                        println!("typed");
                        break;
                    }
                }
            }
            _ => println!("{HELP}"),
        }
        Ok(())
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    mac::main();
    #[cfg(not(target_os = "macos"))]
    println!("macOS only");
}
