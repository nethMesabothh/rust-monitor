//! Desktop pop-ups. Best effort: if the system cannot show one, the program carries on.
//!
//! No extra library: Windows uses PowerShell's toast API, Linux uses `notify-send`.
//! The text is handed over through ENVIRONMENT VARIABLES, never pasted into a script,
//! so a strange hostname or message can never become code.

use std::process::{Child, Command, Stdio};

const MAX_LEN: usize = 200;

/// Removes control characters and cuts the text, so it is safe and fits a pop-up.
pub fn sanitize(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_LEN).collect()
}

#[cfg(windows)]
const TOAST_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'   # any failure becomes a non-zero exit code we can report
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$text = $xml.GetElementsByTagName('text')
$text.Item(0).AppendChild($xml.CreateTextNode($env:RM_TITLE)) | Out-Null
$text.Item(1).AppendChild($xml.CreateTextNode($env:RM_BODY)) | Out-Null
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show($toast)
"#;

/// Shows a pop-up. Returns the helper process so a caller (like `--notify-test`) can wait for it.
pub fn show(title: &str, body: &str) -> std::io::Result<Child> {
    let (title, body) = (sanitize(title), sanitize(body));

    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", TOAST_SCRIPT])
            .env("RM_TITLE", &title)
            .env("RM_BODY", &body)
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no black console flash
        c
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut c = Command::new("notify-send");
        c.args(["--app-name=Rust Monitor", "--", &title, &body]);
        c
    };

    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Fire and forget. A thread waits for the helper so no zombie process is left behind.
pub fn show_detached(title: &str, body: &str) {
    if let Ok(mut child) = show(title, body) {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(sanitize("Disk at 91%\r\n\t(limit 90%)"), "Disk at 91%(limit 90%)");
        assert_eq!(sanitize(&"x".repeat(500)).len(), MAX_LEN);
        assert_eq!(sanitize("`$(calc)` \"quoted\" 'single'"), "`$(calc)` \"quoted\" 'single'"); // harmless: never run as code
        assert_eq!(sanitize(""), "");
    }
}
