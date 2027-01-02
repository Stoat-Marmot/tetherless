fn main() {
    // So the tests also build on a PC that has not packed the window's files.
    std::fs::create_dir_all("../dist").expect("the dist folder can be made");
    // The window can ask for these and nothing else.
    let ours = tauri_build::AppManifest::new().commands(&[
        "home",
        "make_profile",
        "unlock",
        "start_again",
        "change_passphrase",
        "messages",
        "saw_late",
        "read_up_to",
        "send",
        "make_channel",
        "rename_channel",
        "delete_channel",
        "restore_channel",
        "mute_channel",
        "saw_missed",
        "still_here",
        "unsent",
        "close",
        "set_my_name",
        "set_nickname",
        "delete_group",
        "make_group",
        "invite",
        "copy_invite",
        "forget_invite",
        "cancel_invite",
        "change_member",
        "saw_cancelled",
        "join",
        "stop_joining",
        "saved_settings",
        "change_settings",
        "saved_emoji",
        "open_link",
        "copy_link",
        "using",
        "keep_running",
        "fit",
        "blank",
        "quit",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(ours))
        .expect("the window's settings are valid");
}
