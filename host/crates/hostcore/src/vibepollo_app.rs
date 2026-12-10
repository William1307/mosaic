//! The "Mosaic" app in Vibepollo's `apps.json` (ADR-0007, ADR-0009): Vibepollo starts the agent
//! with a session (`detached`, elevated for ADR-0008) and stops it after (`do`/`undo` = `--stop`).
//! The installer adds it with `mosaic-agent --register-app` and removes it with `--unregister-app`;
//! every other app is kept.

use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

/// Fixed, so a reinstall or update replaces our app instead of adding a second one.
pub const APP_UUID: &str = "ABA139CB-90CE-46E2-9BF2-2060AB0E30ED";
/// The Mac launches the app by this name (`MosaicClient --app`).
pub const APP_NAME: &str = "Mosaic";

/// `apps_json` with the Mosaic app for `agent_exe` added, or replaced if it's there.
pub fn register(apps_json: &str, agent_exe: &str) -> Result<String, String> {
    let exe = format!("\"{agent_exe}\""); // Program Files has a space
    let app = json!({
        "name": APP_NAME,
        "uuid": APP_UUID,
        "image-path": "desktop.png",
        "elevated": true,
        "prep-cmd": [{ "do": format!("{exe} --stop"), "undo": format!("{exe} --stop"), "elevated": false }],
        "detached": [exe],
    });
    edit(apps_json, |apps| {
        apps.retain(|a| !is_ours(a));
        apps.push(app);
    })
}

/// `apps_json` without the Mosaic app.
pub fn unregister(apps_json: &str) -> Result<String, String> {
    edit(apps_json, |apps| apps.retain(|a| !is_ours(a)))
}

/// Reads `config_dir/apps.json`, applies `change` (`register`/`unregister`) and writes it back
/// through a temporary file. Waits up to `wait` for the file: Vibepollo creates it on its first start.
pub fn update_file(
    config_dir: &Path,
    wait: Duration,
    change: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    let path = config_dir.join("apps.json");
    let deadline = Instant::now() + wait;
    while !path.exists() {
        if Instant::now() >= deadline {
            return Err(format!(
                "{} doesn't exist: has Vibepollo started once?",
                path.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let old = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let new = change(&old)?;
    let tmp = path.with_extension("json.mosaic-tmp");
    std::fs::write(&tmp, new).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

fn is_ours(app: &Value) -> bool {
    app["uuid"]
        .as_str()
        .is_some_and(|u| u.eq_ignore_ascii_case(APP_UUID))
}

fn edit(apps_json: &str, change: impl FnOnce(&mut Vec<Value>)) -> Result<String, String> {
    let mut root: Value = serde_json::from_str(apps_json).map_err(|e| format!("apps.json: {e}"))?;
    let apps = root
        .get_mut("apps")
        .and_then(Value::as_array_mut)
        .ok_or("apps.json has no \"apps\" list")?;
    change(apps);
    serde_json::to_string_pretty(&root).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vibepollo 2.18.9's apps.json on the dev PC (after its first start).
    const APPS: &str = r#"{
        "apps": [
            {"allow-client-commands": false, "image-path": "desktop.png", "name": "Desktop",
             "uuid": "ECB01480-6529-4406-340B-8994D3DEC059"},
            {"detached": ["steam://open/bigpicture"], "image-path": "steam.png", "name": "Steam Big Picture",
             "prep-cmd": [{"do": "", "elevated": false, "undo": "steam://close/bigpicture"}],
             "uuid": "2ECC7A67-0CFF-0600-DA0E-4769B49BCE23"}
        ],
        "env": {},
        "version": 2
    }"#;
    const EXE: &str = r"C:\Program Files\Mosaic\mosaic-agent.exe";

    fn apps(json: &str) -> Vec<Value> {
        serde_json::from_str::<Value>(json).unwrap()["apps"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn register_adds_the_app_and_keeps_the_others() {
        let out = register(APPS, EXE).unwrap();
        let list = apps(&out);
        assert_eq!(list.len(), 3);
        assert_eq!(list[..2], apps(APPS)[..], "other apps untouched");
        let ours = &list[2];
        assert_eq!(ours["name"], APP_NAME);
        assert_eq!(ours["elevated"], true);
        assert_eq!(ours["detached"][0], format!("\"{EXE}\""));
        assert_eq!(ours["prep-cmd"][0]["undo"], format!("\"{EXE}\" --stop"));
        let root: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(root["version"], 2, "rest of the file kept");
    }

    #[test]
    fn register_twice_keeps_one_app_with_the_new_path() {
        let once = register(APPS, r"C:\old\mosaic-agent.exe").unwrap();
        let once = once.replace(APP_UUID, &APP_UUID.to_lowercase()); // as a hand edit might leave it
        let twice = register(&once, EXE).unwrap();
        let ours: Vec<_> = apps(&twice).into_iter().filter(is_ours).collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0]["detached"][0], format!("\"{EXE}\""));
    }

    #[test]
    fn unregister_removes_only_ours() {
        let out = unregister(&register(APPS, EXE).unwrap()).unwrap();
        assert_eq!(apps(&out), apps(APPS));
        assert_eq!(
            apps(&unregister(APPS).unwrap()),
            apps(APPS),
            "absent: no change"
        );
    }

    #[test]
    fn a_file_without_apps_is_refused() {
        assert!(register("{}", EXE).is_err());
        assert!(register("not json", EXE).is_err());
    }

    #[test]
    fn update_file_waits_for_the_file_then_replaces_it() {
        let dir = std::env::temp_dir().join(format!("mosaic-apps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("apps.json");
        let _ = std::fs::remove_file(&path);
        assert!(update_file(&dir, Duration::ZERO, |s| register(s, EXE)).is_err());
        let writer = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                std::fs::write(path, APPS).unwrap();
            })
        };
        update_file(&dir, Duration::from_secs(5), |s| register(s, EXE)).unwrap();
        writer.join().unwrap();
        assert_eq!(apps(&std::fs::read_to_string(&path).unwrap()).len(), 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
