//! PH1-VALIDATION 교차 플랫폼(Windows·Linux) 시험용 검증 명령 실행 파일 원본입니다.
//! 표준 라이브러리만 쓰며 시험 시작 시 `rustc`로 한 번 컴파일해 사용합니다.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::process;
use std::thread;
use std::time::Duration;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(mode) = args.first().map(String::as_str) else {
        eprintln!("missing mode");
        process::exit(64);
    };
    match mode {
        "--pass" => {
            let msg = args.get(1).map(String::as_str).unwrap_or("validation ok");
            println!("{msg}");
        }
        "--fail" => {
            let code: i32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(2);
            let msg = args.get(2).map(String::as_str).unwrap_or("check failed");
            eprintln!("{msg}");
            process::exit(code);
        }
        "--sleep" => {
            let ms: u64 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(10_000);
            println!("sleeping {ms}ms");
            let _ = io::stdout().flush();
            thread::sleep(Duration::from_millis(ms));
            println!("woke up");
        }
        "--check-file" => {
            let Some(path) = args.get(1) else {
                eprintln!("missing path");
                process::exit(64);
            };
            let Some(expected) = args.get(2) else {
                eprintln!("missing expected text");
                process::exit(64);
            };
            match fs::read_to_string(path) {
                Ok(text) => {
                    let trimmed = text.trim();
                    println!("file={path} content={trimmed}");
                    if trimmed == expected {
                        process::exit(0);
                    } else {
                        eprintln!("mismatch: got '{trimmed}', expected '{expected}'");
                        process::exit(1);
                    }
                }
                Err(err) => {
                    eprintln!("read failed for {path}: {err}");
                    process::exit(3);
                }
            }
        }
        "--long-line" => {
            let len: usize = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(4096);
            let line = "A".repeat(len);
            println!("{line}");
        }
        "--echo-args" => {
            for arg in args.iter().skip(1) {
                println!("arg={arg}");
            }
        }
        other => {
            eprintln!("unknown mode: {other}");
            process::exit(64);
        }
    }
}
