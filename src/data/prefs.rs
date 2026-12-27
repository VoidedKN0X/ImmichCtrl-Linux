// SPDX-License-Identifier: GPL-3.0-only
//! The app's settings (AppSettings.kt): a JSON file in ~/.config/immichctrl.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    // Appearance
    /// "system", "light", "dark" or "black" (as on Android).
    pub theme: String,
    /// Use the phone's accent colour instead of the Ctrl violet (Android: dynamic colour).
    /// "Colour from wallpaper" (on by default since Ctrl Island): the tones come from the phone's
    /// accent colour instead of ImmichCtrl's violet. A new key, so the old switch (off by default
    /// before) doesn't carry over, as on Android.
    pub wallpaper_colour: bool,
    // Photos
    /// Photos per row in the timeline (2 to 7, pinch to change).
    pub columns: u32,
    /// Group the timeline by "day" or "month".
    pub group_by: String,
    pub show_memories: bool,
    /// Partners' photos in your timeline.
    pub with_partners: bool,
    /// This phone's photos that aren't backed up yet, in the timeline.
    pub show_local: bool,
    pub storage_indicator: bool,
    /// Load the original (full size) in the viewer instead of the preview.
    pub load_original: bool,
    pub auto_play_videos: bool,
    pub loop_videos: bool,
    /// The size of videos from the server: 2160 to 480, or 0 for the whole video.
    pub video_size: u32,
    pub confirm_delete: bool,
    /// "ask", "full" or "smaller".
    pub share_size: String,
    pub share_strip_location: bool,
    pub cache_mb: u32,
    // Library
    /// "activity", "created", "name", "photos" (newest activity first by default).
    pub album_sort: String,
    pub album_grid: bool,
    // Slideshow
    pub slide_seconds: u32,
    pub slide_shuffle: bool,
    pub slide_loop: bool,
    // Privacy
    pub read_only: bool,
    /// Use without a server: the photos on this phone only.
    pub phone_only: bool,
    /// Whether the lock is on is in lock.json since 1.0.18 (lockstate.rs). Written here as well, for an older
    /// version that may be installed again. None: these settings don't say.
    pub app_lock: Option<bool>,
    /// Lock again after this many seconds away (0 = straight away).
    pub app_lock_timeout: u32,
    pub app_lock_fingerprint: bool,
    /// Remember the locked-folder PIN, released by the fingerprint.
    pub locked_folder_fingerprint: bool,
    /// The fingers enrolled when that PIN was typed (fprint::fingers): others don't release it.
    pub locked_folder_fingers: String,
    /// Solid panels instead of glass.
    pub reduce_transparency: bool,
    pub show_maps: bool,
    /// A small map in a photo's details.
    pub mini_map: bool,
    /// Offered in other apps' Open with and Share for photos and videos (data/openwith.rs).
    pub open_with: bool,
    // Admin
    pub admin_alerts: bool,
    pub admin_disk_percent: u32,
    // Backup
    pub backup_enabled: bool,
    /// Whose backup it is (kept::mark); empty until the first start of a version that notes it.
    pub backup_account: String,
    pub backup_folders: Vec<String>,
    /// Keep running with the window closed and start at login, so backup runs.
    pub background: bool,
    /// Uploads at the same time (1 to 4).
    pub backup_parallel: u32,
    /// Skip videos larger than this many MB (0 = no limit).
    pub backup_max_video_mb: u64,
    pub backup_wifi_only: bool,
    pub backup_charging_only: bool,
    pub backup_videos_wifi_only: bool,
    /// Only back up what was taken since this date (ISO date, empty = everything).
    pub backup_since: String,
    /// Phone folders become matching Immich albums.
    pub album_sync: bool,
    /// A photo that was edited here goes on top of the one that was backed up before.
    pub stack_edited: bool,
}

impl Prefs {
    /// Automatic backup is on, and for this account.
    pub fn backs_up(&self, owner: &str) -> bool {
        self.backup_enabled && self.backup_account == owner
    }
}

impl Default for Prefs {
    fn default() -> Self {
        let pictures = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures)
            .unwrap_or_else(|| gtk::glib::home_dir().join("Pictures"));
        let videos = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Videos)
            .unwrap_or_else(|| gtk::glib::home_dir().join("Videos"));
        Self {
            theme: "system".into(),
            wallpaper_colour: true,
            columns: 4,
            group_by: "day".into(),
            show_memories: true,
            with_partners: true,
            show_local: true,
            storage_indicator: true,
            load_original: false,
            auto_play_videos: true,
            loop_videos: true,
            video_size: 0,
            confirm_delete: true,
            share_size: "ask".into(),
            share_strip_location: true,
            cache_mb: 1024,
            album_sort: "activity".into(),
            album_grid: true,
            slide_seconds: 5,
            slide_shuffle: false,
            slide_loop: true,
            read_only: false,
            phone_only: false,
            app_lock: None,
            app_lock_timeout: 0,
            app_lock_fingerprint: false,
            locked_folder_fingerprint: false,
            locked_folder_fingers: String::new(),
            reduce_transparency: false,
            show_maps: false,
            mini_map: false,
            open_with: false,
            admin_alerts: true,
            admin_disk_percent: 90,
            backup_enabled: false,
            backup_account: String::new(),
            backup_folders: vec![pictures.display().to_string(), videos.display().to_string()],
            background: true,
            backup_parallel: 2,
            backup_max_video_mb: 0,
            backup_wifi_only: false,
            backup_charging_only: false,
            backup_videos_wifi_only: false,
            backup_since: String::new(),
            album_sync: false,
            stack_edited: false,
        }
    }
}

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("immichctrl").join("settings.json")
}

pub fn load() -> Prefs {
    crate::intact::load(&path())
}

/// The app lock's switch as an older version left it here.
pub fn old_lock() -> (bool, crate::intact::State) {
    let (p, state) = crate::intact::load_checked::<Prefs>(&path());
    match p.app_lock {
        Some(on) => (on, state),
        None if state == crate::intact::State::Good => (false, crate::intact::State::Missing),
        None => (false, state),
    }
}

/// Settings that could only partly be read are written again (the file as it was is kept, intact.rs).
pub fn repair() {
    if old_lock().1 == crate::intact::State::Damaged {
        save(&load());
    }
}

pub fn save(p: &Prefs) {
    // While it isn't known whether the lock is on, the switch can't be written either.
    if crate::data::lock::asking() {
        return;
    }
    let p = &Prefs { app_lock: Some(crate::data::lock::enabled()), ..p.clone() };
    crate::saved::json(p, |j| crate::intact::write(&path(), j));
    set_autostart(p.background && p.backup_enabled);
}

pub fn set_autostart(on: bool) {
    if crate::test_mode() {
        return; // a test instance never starts at login
    }
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.ImmichCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = crate::exe_path();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(file, format!(
        "[Desktop Entry]\nType=Application\nName=ImmichCtrl (backup)\nComment=Backs up your photos to Immich\nExec={exe} --background\nIcon=com.vknxworks.ImmichCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    ));
}
