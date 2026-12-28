//! App nào nên tắt, nên giữ, và tiến trình nào tuyệt đối không đụng tới.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Advice {
    Close,
    Neutral,
    Keep,
}

#[derive(Clone, Debug)]
pub struct AppGroup {
    /// Tên tiến trình chữ thường, không có .exe.
    pub process: String,
    pub name: String,
    pub path: String,
    pub pids: Vec<u32>,
    pub ram: u64,
    pub vram: u64,
    pub advice: Advice,
    pub reason: &'static str,
    pub close: bool,
}

/// Game và anti-cheat: không bao giờ mở handle, không hiện trong danh sách.
pub fn is_game_or_anticheat(process: &str) -> bool {
    process.starts_with("ace-")
        || ["deltaforce", "delta force", "delta_force", "sguard", "anticheat", "beservice"]
            .iter()
            .any(|m| process.contains(m))
}

/// Riêng game đang chơi, không tính trình mở game và anti-cheat vì hai thứ đó có thể chạy sẵn.
pub fn is_game(process: &str) -> bool {
    ["deltaforce", "delta force", "delta_force"].iter().any(|m| process.contains(m)) && !process.contains("launcher")
}

pub fn classify(process: &str) -> (Advice, &'static str) {
    use Advice::*;
    match process {
        "discord" | "discordptb" | "discordcanary" => (Keep, "Voice chat"),
        "steam" | "steamwebhelper" | "garena" | "gxxsvc" | "epicgameslauncher" => (Keep, "Trình mở game"),
        "unikeynt" | "evkey64" | "evkey" | "openkey64" => (Keep, "Gõ tiếng Việt"),
        "lghub" | "lghub_agent" | "razer synapse 3" | "icue" | "steelseriesgg" | "armourycrate" => (Keep, "Chuột, phím"),
        "rtkauduservice64" | "ravcpl64" | "nahimicsvc64" => (Keep, "Âm thanh"),
        "nvcontainer" | "nvidia app" => (Keep, "Driver NVIDIA"),
        "msedgewebview2" => (Keep, "App khác cần"),
        "tabtip" => (Keep, "Bàn phím Windows"),
        "claude" => (Keep, "Đang kết nối"),

        "chrome" | "msedge" | "firefox" | "brave" | "opera" | "browser" => (Close, "Trình duyệt"),
        "lm studio" | "ollama" | "ollama app" | "ollama_llama_server" => (Close, "AI, tốn VRAM"),
        "docker desktop" | "com.docker.backend" | "com.docker.build" | "vmware" | "virtualbox" | "virtualboxvm" => {
            (Close, "Máy ảo, game cấm")
        }
        "autohotkey" | "autohotkey64" | "autohotkeyu64" => (Close, "Macro, game cấm"),
        "cheatengine-x86_64" => (Close, "Game cấm"),
        "teamviewer" | "anydesk" | "parsecd" | "ultraviewer_desktop" => (Close, "Điều khiển từ xa"),
        "code" | "devenv" | "pycharm64" | "idea64" | "studio64" | "postman" => (Close, "Lập trình"),
        "ms-teams" | "teams" | "slack" | "zoom" | "telegram" | "skype" | "zalo" => (Close, "Chat, họp"),
        "onedrive" | "onedrive.sync.service" | "googledrivefs" | "dropbox" => (Close, "Đồng bộ file"),
        "wallpaper64" | "wallpaper32" => (Close, "Hình nền động"),
        "nvidia overlay" | "obs64" | "medal" => (Close, "Trình quay khác"),
        "creative cloud" | "adobe desktop service" => (Close, "Adobe chạy nền"),
        "phoneexperiencehost" | "crossdeviceservice" => (Close, "Liên kết điện thoại"),
        "xboxpcappft" => (Close, "Xbox chạy nền"),
        "jusched" | "jucheck" => (Close, "Cập nhật Java"),
        "spotify" => (Close, "Nghe nhạc"),
        "winword" | "excel" | "powerpnt" => (Close, "Văn phòng"),
        _ => (Neutral, ""),
    }
}

/// Trình mở Delta Force có nhiều tên tiến trình khác nhau, nên xét thêm tên hiển thị.
pub fn classify_named(process: &str, name: &str) -> (Advice, &'static str) {
    let name = name.to_lowercase();
    if name.contains("delta force") || name.contains("garena") {
        return (Advice::Keep, "Trình mở game");
    }
    classify(process)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_touches_game_or_anticheat() {
        for p in ["deltaforceclient-win64-shipping", "sguard64", "sguardsvc64", "ace-tray"] {
            assert!(is_game_or_anticheat(p), "{p}");
        }
        for p in ["discord", "chrome", "interface-x"] {
            assert!(!is_game_or_anticheat(p), "{p}");
        }
    }

    #[test]
    fn launcher_and_anticheat_are_not_the_game() {
        assert!(is_game("deltaforceclient-win64-shipping"));
        for p in ["deltaforcelauncher", "delta force launcher", "sguard64", "ace-tray", "discord"] {
            assert!(!is_game(p), "{p}");
        }
    }

    #[test]
    fn keeps_discord_closes_browsers() {
        assert_eq!(classify("discord").0, Advice::Keep);
        assert_eq!(classify("msedge").0, Advice::Close);
        assert_eq!(classify_named("df_app", "Delta Force").0, Advice::Keep);
        assert_eq!(classify_named("msedge", "Microsoft Edge").0, Advice::Close);
        assert_eq!(classify("something").0, Advice::Neutral);
    }
}
