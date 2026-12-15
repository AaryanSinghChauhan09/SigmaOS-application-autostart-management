#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! sigmaos-autostart — manage XDG autostart entries.
//!
//! usage: sigmaos-autostart <command>
//!   list                     all effective autostart entries
//!   get <id>                 one entry
//!   enable <id>              remove Hidden override
//!   disable <id>             write Hidden=true override
//!   remove <id>              delete user override
//!
//! Honors XDG_CONFIG_HOME; system dirs /etc/xdg/autostart and
//! /usr/share/autostart are read for listing/precedence.

use std::process::ExitCode;

use application_autostart_management::AutostartManager;

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-autostart: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-autostart <command>\n\
         \n\
         commands:\n\
         \x20 list\n\
         \x20 get <id>\n\
         \x20 enable <id>\n\
         \x20 disable <id>\n\
         \x20 remove <id>";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        help();
    }
    let mgr = AutostartManager::new();
    let Some(cmd) = args.first().map(String::as_str) else {
        usage()
    };
    let rest = &args[1..];

    match cmd {
        "list" => match mgr.list() {
            Ok(entries) => {
                for e in &entries {
                    println!(
                        "{}\t{}\t{}\t{}",
                        e.id,
                        if e.hidden { "disabled" } else { "enabled" },
                        if e.user_override { "user" } else { "system" },
                        e.name
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "get" => {
            let Some(id) = rest.first() else { usage() };
            match mgr.get(id) {
                Ok(Some(e)) => {
                    println!("Id: {}", e.id);
                    println!("Name: {}", e.name);
                    println!("Exec: {}", e.exec);
                    println!("Hidden: {}", e.hidden);
                    println!("UserOverride: {}", e.user_override);
                    println!("Path: {}", e.path.display());
                    ExitCode::SUCCESS
                }
                Ok(None) => fail(format!("no autostart entry for {id}")),
                Err(e) => fail(e),
            }
        }
        "enable" => match rest.first() {
            Some(id) => match mgr.enable(id) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(e),
            },
            None => usage(),
        },
        "disable" => match rest.first() {
            Some(id) => match mgr.disable(id) {
                Ok(p) => {
                    println!("disabled via {}", p.display());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            },
            None => usage(),
        },
        "remove" => match rest.first() {
            Some(id) => match mgr.remove(id) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(e),
            },
            None => usage(),
        },
        _ => usage(),
    }
}
