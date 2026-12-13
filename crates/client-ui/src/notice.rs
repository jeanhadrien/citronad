//! Reusable global user notices: blocking [`Alert`] modals (single `OK` or
//! multi-choice prompts) and non-blocking corner [`Toast`] notifications
//! (`Info`, `Warning`, `Error`).
//!
//! Mounted on [`NoticeLayer`] above both in-game overlays and the menu. Any UI
//! system can push an alert or toast through [`Notices`], and callers with
//! choice modals read [`AlertResolved`].

use std::collections::VecDeque;

use bevy::prelude::*;
use bevy::ui::FocusPolicy;
use bevy_flair::prelude::ClassList;
use client_core::play::{MenuState, UiSound};
use client_session::connection::{
    ConnectEnded, ConnectResult, DisconnectReason, Session, SessionEnded,
};

use crate::icons::Icon;
use crate::shell::{NoticeLayer, UiFonts};

/// How long a toast stays visible before auto-dismissing (seconds).
const TOAST_LIFETIME_SECS: f32 = 4.0;
/// Maximum number of simultaneous toasts stacked in the corner.
const MAX_TOASTS: usize = 4;

/// Severity level shared by [`Alert`] modals and [`Toast`] notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

impl NoticeLevel {
    fn class(self) -> &'static str {
        match self {
            Self::Info => "notice-info",
            Self::Warning => "notice-warn",
            Self::Error => "notice-error",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Info => Icon::CircleDot,
            Self::Warning => Icon::AlertTriangle,
            Self::Error => Icon::AlertTriangle,
        }
    }
}

/// Visual emphasis of a button on an [`Alert`] modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertButtonStyle {
    Primary,
    Secondary,
    Danger,
}

impl AlertButtonStyle {
    fn class(self) -> &'static str {
        match self {
            Self::Primary => "btn btn-primary",
            Self::Secondary => "btn",
            Self::Danger => "btn btn-danger",
        }
    }
}

/// One button on an [`Alert`] modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertButton {
    pub label: String,
    pub style: AlertButtonStyle,
}

impl AlertButton {
    pub fn primary(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: AlertButtonStyle::Primary,
        }
    }

    pub fn secondary(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: AlertButtonStyle::Secondary,
        }
    }

    pub fn danger(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            style: AlertButtonStyle::Danger,
        }
    }
}

/// A blocking modal dialog shown centered over a dimmed scrim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    /// Optional caller tag forwarded in [`AlertResolved`] so systems can match
    /// which choice the user picked.
    pub tag: Option<&'static str>,
    pub level: NoticeLevel,
    pub title: String,
    pub body: String,
    pub buttons: Vec<AlertButton>,
    /// Whether `Escape` dismisses the modal (emits `choice: None`).
    pub dismissible: bool,
}

impl Alert {
    /// Simple informational / error alert with a single `OK` button.
    pub fn ok(level: NoticeLevel, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            tag: None,
            level,
            title: title.into(),
            body: body.into(),
            buttons: vec![AlertButton::primary("OK")],
            dismissible: true,
        }
    }

    /// Modal with custom choice buttons, identified by `tag` in [`AlertResolved`].
    pub fn choice(
        tag: &'static str,
        level: NoticeLevel,
        title: impl Into<String>,
        body: impl Into<String>,
        buttons: Vec<AlertButton>,
    ) -> Self {
        Self {
            tag: Some(tag),
            level,
            title: title.into(),
            body: body.into(),
            buttons,
            dismissible: true,
        }
    }
}

/// Emitted whenever the active [`Alert`] is closed by a button click or `Escape`.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct AlertResolved {
    pub tag: Option<&'static str>,
    /// Index into `Alert::buttons`, or `None` when dismissed via `Escape`.
    pub choice: Option<usize>,
}

/// One live toast in the corner stack.
#[derive(Clone, Debug)]
struct ActiveToast {
    id: u64,
    level: NoticeLevel,
    message: String,
    remaining_secs: f32,
}

/// Central queue of active [`Alert`] modals and corner toasts.
#[derive(Resource, Default)]
pub struct Notices {
    alerts: VecDeque<Alert>,
    toasts: Vec<ActiveToast>,
    next_toast_id: u64,
    dirty: bool,
}

impl Notices {
    /// Whether a blocking alert modal is currently on screen.
    pub fn has_alert(&self) -> bool {
        !self.alerts.is_empty()
    }

    /// Push a custom [`Alert`] onto the modal queue.
    pub fn push_alert(&mut self, alert: Alert) {
        self.alerts.push_back(alert);
        self.dirty = true;
    }

    /// Convenience for a single-`OK` alert modal.
    pub fn alert_ok(
        &mut self,
        level: NoticeLevel,
        title: impl Into<String>,
        body: impl Into<String>,
    ) {
        self.push_alert(Alert::ok(level, title, body));
    }

    /// Push a corner toast with the given [`NoticeLevel`].
    pub fn toast(&mut self, level: NoticeLevel, message: impl Into<String>) {
        self.next_toast_id += 1;
        self.toasts.push(ActiveToast {
            id: self.next_toast_id,
            level,
            message: message.into(),
            remaining_secs: TOAST_LIFETIME_SECS,
        });
        while self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.dirty = true;
    }

    pub fn toast_info(&mut self, message: impl Into<String>) {
        self.toast(NoticeLevel::Info, message);
    }

    pub fn toast_warn(&mut self, message: impl Into<String>) {
        self.toast(NoticeLevel::Warning, message);
    }

    pub fn toast_error(&mut self, message: impl Into<String>) {
        self.toast(NoticeLevel::Error, message);
    }

    fn resolve_front(
        &mut self,
        choice: Option<usize>,
        resolved: &mut MessageWriter<AlertResolved>,
    ) {
        if let Some(alert) = self.alerts.pop_front() {
            resolved.write(AlertResolved {
                tag: alert.tag,
                choice,
            });
            self.dirty = true;
        }
    }
}

#[derive(Component)]
struct AlertChoiceButton(usize);

#[derive(Component)]
struct ToastDismissButton(u64);

/// Install the global alert modal and toast notification systems.
pub fn add_notices(app: &mut App) {
    app.init_resource::<Notices>();
    app.add_message::<AlertResolved>();
    app.add_observer(on_connect_ended);
    app.add_observer(on_session_ended);
    app.add_systems(
        PreUpdate,
        alert_escape_controls.before(crate::menu::menu_controls),
    );
    app.add_systems(
        Update,
        (tick_toasts, handle_notice_clicks, rebuild_notices_ui).chain(),
    );
}

/// Pop an error alert when a connection attempt fails, times out, or is refused.
/// Manual cancellations and successful admissions stay silent.
fn on_connect_ended(
    ev: On<ConnectEnded>,
    session: Res<Session>,
    mut notices: ResMut<Notices>,
    mut sounds: MessageWriter<UiSound>,
) {
    let title = match ev.result {
        ConnectResult::Admitted | ConnectResult::Cancelled => return,
        ConnectResult::Rejected => "Connection Refused",
        ConnectResult::TimedOut => "Connection Timed Out",
        ConnectResult::Failed => "Could Not Connect",
    };
    let detail = if session.status.trim().is_empty() {
        "Unable to reach the server.".to_owned()
    } else {
        session.status.clone()
    };
    notices.alert_ok(NoticeLevel::Error, title, detail);
    sounds.write(UiSound::Back);
}

/// Pop a warning alert when an active session drops unexpectedly.
/// User-initiated disconnects (`DisconnectReason::Left`) stay silent.
fn on_session_ended(
    ev: On<SessionEnded>,
    session: Res<Session>,
    mut notices: ResMut<Notices>,
    mut sounds: MessageWriter<UiSound>,
) {
    let title = match ev.reason {
        DisconnectReason::Left => return,
        DisconnectReason::TimedOut => "Connection Lost",
        DisconnectReason::Failed => "Disconnected",
    };
    let detail = if session.status.trim().is_empty() {
        "Lost connection to the server.".to_owned()
    } else {
        session.status.clone()
    };
    notices.alert_ok(NoticeLevel::Warning, title, detail);
    sounds.write(UiSound::Back);
}

/// When an alert modal is open, `Escape` dismisses it instead of closing or
/// navigating the menu underneath.
fn alert_escape_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut notices: ResMut<Notices>,
    mut menu: ResMut<MenuState>,
    mut resolved: MessageWriter<AlertResolved>,
    mut sounds: MessageWriter<UiSound>,
) {
    let Some(front) = notices.alerts.front() else {
        return;
    };
    if keys.just_pressed(KeyCode::Escape) {
        if front.dismissible {
            notices.resolve_front(None, &mut resolved);
            sounds.write(UiSound::Back);
        }
        menu.block_this_frame = true;
    } else if keys.just_pressed(KeyCode::Enter) && front.buttons.len() == 1 {
        notices.resolve_front(Some(0), &mut resolved);
        sounds.write(UiSound::Confirm);
        menu.block_this_frame = true;
    }
}

fn tick_toasts(time: Res<Time<Real>>, mut notices: ResMut<Notices>) {
    if notices.toasts.is_empty() {
        return;
    }
    let dt = time.delta_secs();
    let before = notices.toasts.len();
    for toast in &mut notices.toasts {
        toast.remaining_secs -= dt;
    }
    notices.toasts.retain(|t| t.remaining_secs > 0.0);
    if notices.toasts.len() != before {
        notices.dirty = true;
    }
}

fn handle_notice_clicks(
    mut notices: ResMut<Notices>,
    mut resolved: MessageWriter<AlertResolved>,
    mut sounds: MessageWriter<UiSound>,
    alert_btns: Query<(&Interaction, &AlertChoiceButton), Changed<Interaction>>,
    toast_btns: Query<(&Interaction, &ToastDismissButton), Changed<Interaction>>,
) {
    for (interaction, btn) in &alert_btns {
        if *interaction == Interaction::Pressed {
            notices.resolve_front(Some(btn.0), &mut resolved);
            sounds.write(UiSound::Confirm);
            return;
        }
    }
    for (interaction, toast) in &toast_btns {
        if *interaction == Interaction::Pressed {
            let before = notices.toasts.len();
            notices.toasts.retain(|t| t.id != toast.0);
            if notices.toasts.len() != before {
                notices.dirty = true;
            }
        }
    }
}

fn rebuild_notices_ui(
    mut commands: Commands,
    mut notices: ResMut<Notices>,
    fonts: Option<Res<UiFonts>>,
    layers: Query<Entity, With<NoticeLayer>>,
    children: Query<&Children>,
) {
    if !notices.dirty {
        return;
    }
    let Some(fonts) = fonts else {
        return;
    };
    let Ok(layer) = layers.single() else {
        return;
    };
    notices.dirty = false;

    if let Ok(kids) = children.get(layer) {
        for child in kids.iter() {
            commands.entity(child).despawn();
        }
    }

    if notices.alerts.is_empty() && notices.toasts.is_empty() {
        return;
    }

    commands.entity(layer).with_children(|root| {
        if !notices.toasts.is_empty() {
            root.spawn((
                Node::default(),
                ClassList::new("toast-stack"),
                Pickable::IGNORE,
            ))
            .with_children(|stack| {
                for toast in &notices.toasts {
                    let cls = format!("toast {}", toast.level.class());
                    stack
                        .spawn((
                            Button,
                            Node::default(),
                            ClassList::new(&cls),
                            ToastDismissButton(toast.id),
                        ))
                        .with_children(|item| {
                            item.spawn((
                                Text::new(toast.level.icon().as_str()),
                                TextFont {
                                    font: FontSource::Handle(fonts.icons.clone()),
                                    ..default()
                                },
                                ClassList::new("icon-sm toast-icon"),
                            ));
                            item.spawn((
                                Text::new(toast.message.clone()),
                                ClassList::new("toast-text"),
                            ));
                        });
                }
            });
        }

        if let Some(alert) = notices.alerts.front() {
            let card_cls = format!("alert-card {}", alert.level.class());
            root.spawn((
                Node::default(),
                ClassList::new("alert-scrim"),
                FocusPolicy::Block,
                Interaction::default(),
            ))
            .with_children(|scrim| {
                scrim
                    .spawn((Node::default(), ClassList::new(&card_cls)))
                    .with_children(|card| {
                        card.spawn((Node::default(), ClassList::new("alert-header")))
                            .with_children(|hdr| {
                                hdr.spawn((
                                    Text::new(alert.level.icon().as_str()),
                                    TextFont {
                                        font: FontSource::Handle(fonts.icons.clone()),
                                        ..default()
                                    },
                                    ClassList::new("icon alert-icon"),
                                ));
                                hdr.spawn((
                                    Text::new(alert.title.clone()),
                                    ClassList::new("alert-title"),
                                ));
                            });
                        card.spawn((Text::new(alert.body.clone()), ClassList::new("alert-body")));
                        card.spawn((Node::default(), ClassList::new("alert-actions")))
                            .with_children(|actions| {
                                for (idx, button) in alert.buttons.iter().enumerate() {
                                    actions
                                        .spawn((
                                            Button,
                                            Node::default(),
                                            ClassList::new(button.style.class()),
                                            AlertChoiceButton(idx),
                                        ))
                                        .with_children(|b| {
                                            b.spawn(Text::new(button.label.clone()));
                                        });
                                }
                            });
                    });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_cap_at_max_and_preserve_newest() {
        let mut notices = Notices::default();
        for i in 0..6 {
            notices.toast_info(format!("msg {i}"));
        }
        assert_eq!(notices.toasts.len(), MAX_TOASTS);
        assert_eq!(notices.toasts[0].message, "msg 2");
        assert_eq!(notices.toasts[MAX_TOASTS - 1].message, "msg 5");
    }

    #[test]
    fn alert_queue_resolves_fifo() {
        let mut notices = Notices::default();
        notices.alert_ok(NoticeLevel::Error, "First", "A");
        notices.push_alert(Alert::choice(
            "confirm",
            NoticeLevel::Warning,
            "Second",
            "B",
            vec![
                AlertButton::secondary("Cancel"),
                AlertButton::danger("Delete"),
            ],
        ));
        assert!(notices.has_alert());
        assert_eq!(notices.alerts.front().unwrap().title, "First");
        notices.alerts.pop_front();
        assert_eq!(notices.alerts.front().unwrap().tag, Some("confirm"));
    }
}
