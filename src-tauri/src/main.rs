#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod ipc;
mod shell;
mod ui_server;

fn main() {
    shell::run();
}
