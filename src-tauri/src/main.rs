#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod awareness;
mod computer;
mod desktop;
mod docread;
mod facelock;
mod file_memory;
mod gesture;
mod ipc;
mod localdata;
mod media;
mod memory_core;
mod presence;
mod ptt;
mod remote;
mod search;
mod shell;
mod skills;
mod system;
mod ui_server;
mod updater;
mod util;
mod visual_memory;
mod voice;
mod wake_word;

fn main() {
    shell::run();
}
