//! The table `hud.set` takes.

use game::api::{BannerKind, HudBanner, HudBar, HudCounter, HudRect, ModeHud};
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct HudSpec {
    step: Option<(u32, u32)>,
    message: Option<String>,
    prompt: Option<String>,
    input_ready: bool,
    objective: Option<String>,
    banner: Option<BannerSpec>,
    show_keys: bool,
    pulse_rubber: bool,
    goal_area: Option<[f32; 4]>,
    secs_left: Option<u32>,
    counters: Vec<CounterSpec>,
    bars: Vec<BarSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BannerSpec {
    text: String,
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CounterSpec {
    label: String,
    value: CounterValue,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CounterValue {
    Int(i64),
    Number(f64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BarSpec {
    label: String,
    fraction: f32,
}

impl HudSpec {
    pub fn into_hud(self) -> Result<ModeHud, String> {
        let banner = self
            .banner
            .map(|banner| {
                let kind = match banner.kind.as_deref().unwrap_or("info") {
                    "info" => BannerKind::Info,
                    "pass" => BannerKind::Pass,
                    "fail" => BannerKind::Fail,
                    "done" => BannerKind::Done,
                    "error" => BannerKind::Error,
                    other => return Err(format!("unknown banner kind {other:?}")),
                };
                Ok(HudBanner {
                    text: banner.text,
                    kind,
                })
            })
            .transpose()?;
        if self
            .goal_area
            .is_some_and(|area| !area.iter().all(|v| v.is_finite()))
        {
            return Err("goal_area is not finite".to_owned());
        }
        Ok(ModeHud {
            step: self.step,
            message: self.message,
            prompt: self.prompt,
            input_ready: self.input_ready,
            objective: self.objective,
            banner,
            show_keys: self.show_keys,
            pulse_rubber: self.pulse_rubber,
            goal_area: self.goal_area.map(|[x1, y1, x2, y2]| HudRect {
                min: [x1.min(x2), y1.min(y2)],
                max: [x1.max(x2), y1.max(y2)],
            }),
            secs_left: self.secs_left,
            counters: self
                .counters
                .into_iter()
                .map(|counter| HudCounter {
                    label: counter.label,
                    value: match counter.value {
                        CounterValue::Int(v) => v.to_string(),
                        CounterValue::Number(v) => v.to_string(),
                        CounterValue::Text(v) => v,
                    },
                })
                .collect(),
            bars: self
                .bars
                .into_iter()
                .map(|bar| HudBar {
                    label: bar.label,
                    fraction: bar.fraction,
                })
                .collect(),
            error: None,
        })
    }
}
