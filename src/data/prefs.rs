// SPDX-License-Identifier: GPL-3.0-only
//! The app's settings (AppSettings.kt): a JSON file in ~/.config/immichctrl.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Photos per row in the timeline (2 to 7, pinch to change).
    pub columns: u32,
    /// Group the timeline by "day" or "month".
    pub group_by: String,
    /// Automatic backup of the folders below.
    pub backup_enabled: bool,
    pub backup_folders: Vec<String>,
    /// Keep running with the window closed and start at login, so backup runs.
    pub background: bool,
    /// Uploads at the same time (1 to 4).
    pub backup_parallel: u32,
    /// Skip videos larger than this many MB (0 = no limit).
    pub backup_max_video_mb: u64,
    pub show_maps: bool,
    /// "system", "light", "dark" or "black" (as on Android).
    pub theme: String,
}

impl Default for Prefs {
    fn default() -> Self {
        let pictures = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures)
            .unwrap_or_else(|| gtk::glib::home_dir().join("Pictures"));
        let videos = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Videos)
            .unwrap_or_else(|| gtk::glib::home_dir().join("Videos"));
        Self {
            columns: 4,
            group_by: "day".into(),
            backup_enabled: false,
            backup_folders: vec![pictures.display().to_string(), videos.display().to_string()],
            background: true,
            backup_parallel: 2,
            backup_max_video_mb: 0,
            show_maps: true,
            theme: "system".into(),
        }
    }
}

fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("immichctrl").join("settings.json")
}

pub fn load() -> Prefs {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(p: &Prefs) {
    let path = path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(j) = serde_json::to_vec_pretty(p) {
        let _ = std::fs::write(path, j);
    }
    set_autostart(p.background && p.backup_enabled);
}

pub fn set_autostart(on: bool) {
    let dir = gtk::glib::user_config_dir().join("autostart");
    let file = dir.join("com.vknxworks.ImmichCtrl.Background.desktop");
    if !on {
        let _ = std::fs::remove_file(file);
        return;
    }
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "immichctrl".into());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(file, format!(
        "[Desktop Entry]\nType=Application\nName=ImmichCtrl (backup)\nComment=Backs up your photos to Immich\nExec={exe} --background\nIcon=com.vknxworks.ImmichCtrl\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    ));
}
