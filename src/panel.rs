//! JSON sidecar contract for the Tauri control panel. Live playback stays
//! in the existing Windows service or trayless worker after the UI exits.
use crate::{
    background, clock, fail, gui, home, localize, manage,
    media::{self, Res},
    offline, service, shared, stop_background, tr, Action, Player, Settings, Source,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::mpsc, thread, time::Duration};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Status,
    Gallery,
    Preview,
    Start,
    Background,
    Stop,
    Install,
    SyncService,
    ServiceStart,
    ServiceStop,
    Uninstall,
    Rate,
    Light,
    Offline,
}

#[derive(Deserialize)]
struct Request {
    action: Operation,
    source: Option<String>,
    fps: Option<u32>,
    overlay: Option<u32>,
    rotation: Option<u32>,
    rate: Option<u32>,
    light: Option<service::Light>,
    offline: Option<offline::Options>,
    #[serde(default)]
    upload: bool,
}

impl Request {
    fn settings(&self) -> Res<Settings> {
        let mut cfg = Settings::read();
        if let Some(key) = self.source.as_deref() {
            let source = Source::parse(key).ok_or(tr("素材不可用", "Media unavailable"))?;
            if cfg.source != source {
                cfg.overlay = media::default_overlay(&source);
                cfg.source = source;
            }
        }
        cfg.fps = self.fps.unwrap_or(cfg.fps);
        cfg.overlay = self.overlay.unwrap_or(cfg.overlay);
        cfg.rotation = self.rotation.unwrap_or(cfg.rotation);
        cfg.check()?;
        Ok(cfg)
    }

    fn execute(self) -> Res<Value> {
        use Operation::*;
        match self.action {
            Gallery => return gallery(&home()),
            Preview => {
                let image = if self.source.as_deref() == Some("standby") {
                    encoded(&clock::standby()?)?
                } else {
                    let cfg = self.settings()?;
                    let mut p = Player::load(&cfg, true, |_| Ok(()))?;
                    if p.clock.is_some() || p.overlay.is_some() {
                        thread::sleep(Duration::from_millis(100));
                    }
                    p.frame(Duration::ZERO)?;
                    uri(&p.masked_jpeg()?)
                };
                return Ok(json!({"image":image}));
            }
            Status => (),
            SyncService => service::sync_service()?,
            Rate => service::set_monitor_rate(self.rate.ok_or("Missing rate")?)?,
            Light => {
                let light = self.light.ok_or("Missing light")?;
                if light.level > 100 {
                    return Err("Invalid brightness".into());
                }
                light.save()?;
            }
            Offline => {
                let opt = self.offline.ok_or("Missing offline options")?;
                offline::Options::parse(opt.pack())?;
                let src = if self.upload {
                    if self.source.is_none() || opt.mode == 2 {
                        return Err("Invalid offline media".into());
                    }
                    Some(self.settings()?)
                } else {
                    None
                };
                offline::apply(opt, src, &shared(false))?;
            }
            Start | Background => crate::launch_background(&self.settings()?, &shared(false))?,
            Stop => stop_background(),
            Install | ServiceStart | ServiceStop | Uninstall => {
                let action = match self.action {
                    Install => Action::Install(self.settings()?),
                    ServiceStart => Action::ServiceStart,
                    ServiceStop => Action::ServiceStop,
                    Uninstall => Action::Uninstall,
                    _ => unreachable!(),
                };
                if matches!(action, Action::Install(_) | Action::ServiceStart) {
                    stop_background()
                }
                let (_tx, rx) = mpsc::channel();
                manage(action, &rx, &mut None, &shared(false))?;
            }
        }
        Ok(snapshot())
    }
}

fn snapshot() -> Value {
    let cfg = Settings::read();
    let state = match service::status() {
        Ok(service::Status::Running) => "running",
        Ok(service::Status::Stopped) => "stopped",
        Ok(service::Status::Missing) => "missing",
        Ok(service::Status::Pending) => "pending",
        Err(_) => "unknown",
    };
    let diagnostics: Vec<_> = service::diagnostics()
        .unwrap_or_else(|e| vec![e])
        .iter()
        .map(|s| localize(s))
        .collect();
    json!({
        "engineVersion":env!("CARGO_PKG_VERSION"),"serviceVersion":service::installed_version().ok().flatten(),"service":state,"background":background::Signal::running(),
        "rate":service::monitor_rate().unwrap_or(clock::HZ as u32),
        "light":service::Light::load().unwrap_or_default(),
        "offline":service::offline_options().unwrap_or_default(),
        "source":cfg.source.key(),"rotation":cfg.rotation,"overlay":cfg.overlay,
        "fps":cfg.fps,"diagnostics":diagnostics,
    })
}

fn uri(bytes: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes))
}
fn encoded(rgb: &[u8]) -> Res<String> {
    let mut data = Vec::new();
    media::encode(rgb, 0, &mut data)?;
    Ok(uri(&data))
}

fn gallery(root: &Path) -> Res<Value> {
    let mut assets = Vec::new();
    for item in gui::gallery(root) {
        let thumb = if item.source.is_clock() {
            Some(encoded(&clock::Clock::sample(item.source.lime())?)?)
        } else if item.thumb.metadata().is_ok_and(|m| m.len() <= 512 * 1024) {
            fs::read(&item.thumb)
                .ok()
                .filter(|data| data.starts_with(&[255, 216, 255]))
                .map(|data| uri(&data))
        } else {
            None
        };
        assets.push(json!({
            "name":item.display_name(false),"group":item.group,
            "source":item.source.key(),"thumb":thumb
        }));
    }
    Ok(json!({"assets":assets}))
}

pub fn run(path: &Path) -> Res<String> {
    let bytes = fs::read(path).map_err(fail)?;
    let request: Request = serde_json::from_slice(&bytes).map_err(fail)?;
    request.execute().map(|v| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_rates_and_commands() {
        for n in 0..=31 {
            assert_eq!(service::set_monitor_rate(n).is_ok(), (1..=30).contains(&n));
        }
        for input in [
            r#"{"action":"rate","rate":1.5}"#,
            r#"{"action":"unsupported"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(input).is_err());
        }
    }
    #[test]
    fn clock_gallery_and_standby() {
        let gallery = gallery(Path::new("nonexistent-test-fixture")).unwrap();
        let items = gallery["assets"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        for asset in items {
            assert!(asset["thumb"]
                .as_str()
                .unwrap()
                .starts_with("data:image/jpeg;base64,"));
            assert!(Source::parse(asset["source"].as_str().unwrap())
                .unwrap()
                .is_clock());
        }
        let request: Request =
            serde_json::from_str(r#"{"action":"preview","source":"standby"}"#).unwrap();
        let image = request.execute().unwrap();
        let raw = STANDARD
            .decode(image["image"].as_str().unwrap().split_once(',').unwrap().1)
            .unwrap();
        assert!(crate::device::is_screen_jpeg(&raw))
    }
}
