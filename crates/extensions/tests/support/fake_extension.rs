//! Synthetic protocol peer. Packaged releases build only the app binaries.
use serde_json::{Value, json};
use std::io::{BufRead, Write};

fn reply(value: Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}
fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "arguments" {
        std::fs::write(
            "arguments.json",
            serde_json::to_vec(&std::env::args().skip(2).collect::<Vec<_>>()).unwrap(),
        )
        .unwrap();
    }
    if let Some(number) = mode.strip_prefix("handle:") {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::SetEvent;
        let raw: usize = number.parse().unwrap();
        // SAFETY: synthetic parent event; invalid handles are expected to fail.
        let inherited = unsafe { SetEvent(HANDLE(raw as *mut _)) }.is_ok();
        std::fs::write("inherited-handle.txt", inherited.to_string()).unwrap();
    }
    if mode == "descendant" {
        std::fs::write("descendant.pid", std::process::id().to_string()).unwrap();
        loop {
            std::thread::park();
        }
    }
    std::fs::write("process.pid", std::process::id().to_string()).unwrap();
    if mode == "stderr" {
        let bytes = std::fs::read("stderr-next").unwrap_or_else(|_| {
            let mut bytes = vec![b'y'; 128 * 1024];
            bytes.extend_from_slice(&[b'x'; 4096]);
            bytes
        });
        std::io::stderr().write_all(&bytes).unwrap();
        if bytes != b"healthy" {
            std::process::exit(17);
        }
    }
    if mode == "crash" {
        std::process::exit(17);
    }
    if mode == "hang" {
        loop {
            std::thread::park();
        }
    }
    if mode == "tree" {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("descendant")
            .spawn()
            .unwrap();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    let env_ok = std::env::vars_os().all(|(key, _)| {
        ["SYSTEMROOT", "PATH", "TEMP", "TMP"]
            .contains(&key.to_string_lossy().to_uppercase().as_str())
    });
    std::fs::write("environment-ok", env_ok.to_string()).unwrap();
    {
        use windows::Win32::System::JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: sized, writable output buffer; queries this synthetic process's job.
        unsafe {
            QueryInformationJobObject(
                None,
                JobObjectExtendedLimitInformation,
                &mut limits as *mut _ as *mut _,
                std::mem::size_of_val(&limits) as u32,
                None,
            )
            .unwrap();
        }
        std::fs::write(
            "job-limits",
            format!(
                "{} {}",
                limits.ProcessMemoryLimit, limits.BasicLimitInformation.ActiveProcessLimit
            ),
        )
        .unwrap();
    }
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let message: Value = serde_json::from_str(&line).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(if mode == "transition" {
                format!("wire-{}.jsonl", std::process::id())
            } else {
                "wire.jsonl".into()
            })
            .unwrap();
        writeln!(file, "{line}").unwrap();
        match message["method"].as_str() {
            Some("initialize") => {
                eprintln!("fake-session-key must never be logged");
                if mode == "malformed" {
                    println!("{{broken");
                    return;
                }
                if mode == "oversize" {
                    println!("{}", "x".repeat(65537));
                    return;
                }
                reply(json!({"jsonrpc":"2.0","id":message["id"],"result":{"api_version":1}}));
                if mode == "requests" {
                    for id in 0..25 {
                        reply(json!({"jsonrpc":"2.0","id":id,"method":"queue.get"}));
                    }
                }
                if mode == "snapshot" || mode == "transition" {
                    for (id, method) in ["queue.get", "now_playing.get"].into_iter().enumerate() {
                        reply(json!({"jsonrpc":"2.0","id":id,"method":method}));
                    }
                }
                if mode == "timeouts" {
                    for id in 0..3 {
                        reply(json!({"jsonrpc":"2.0","id":id,"method":"playback.play"}));
                    }
                }
                if mode == "slow" {
                    loop {
                        std::thread::park();
                    }
                }
            }
            Some("shutdown") => {
                if mode == "transition" {
                    // Use the full shutdown grace period to hold the manager in its wait.
                    std::fs::write(format!("shutdown-{}", std::process::id()), "seen").unwrap();
                    continue;
                }
                std::fs::write("shutdown-seen", "yes").unwrap();
                return;
            }
            _ => {}
        }
    }
}
