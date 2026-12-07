//! `o2man` desktop GUI entry point.
//!
//! The UI holds presentation state only. Every `OpenObserve` call runs on a
//! worker thread, so the window stays responsive. Destructive actions need a
//! second click to confirm.

use iced::futures::channel::oneshot;
use iced::widget::{button, column, pick_list, row, scrollable, text, text_input};
use iced::{Element, Length, Task, Theme};
use o2man_shared::openobserve::tokens::{IngestionToken, RumToken};
use o2man_shared::openobserve::users::{NewUser, Role, User};
use o2man_shared::openobserve::{Client, Config, Error as ApiError};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("o2man")
        .window_size((640.0, 760.0))
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Users,
    Tokens,
}

/// Actions that remove data or replace a secret. Each needs a second click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Danger {
    RemoveUser,
    ResetIngestion,
    ResetRum,
}

#[derive(Debug, Clone)]
enum Status {
    Info(String),
    Error(String),
}

#[derive(Debug)]
struct App {
    name: String,
    /// `OpenObserve` settings read from the environment at startup.
    settings: Result<Config, String>,
    tab: Tab,
    busy: bool,
    status: Option<Status>,
    armed: Option<Danger>,
    reveal: bool,

    users: Vec<User>,
    user_email: String,
    user_password: String,
    user_role: Role,

    ingestion: Option<IngestionToken>,
    rum: Option<RumToken>,
}

/// Successful result of a background job.
#[derive(Debug, Clone)]
enum Outcome {
    Connected {
        streams: usize,
    },
    Users {
        users: Vec<User>,
        note: Option<String>,
    },
    Ingestion {
        token: IngestionToken,
        note: Option<String>,
    },
    Rum {
        token: RumToken,
        note: Option<String>,
    },
}

#[derive(Debug, Clone)]
enum Message {
    NameChanged(String),
    CheckConnection,
    TabSelected(Tab),
    Finished(Result<Outcome, String>),

    RefreshUsers,
    UserEmailChanged(String),
    UserPasswordChanged(String),
    UserRoleSelected(Role),
    CreateUser,
    SetUserRole,
    RemoveUser,

    LoadIngestion,
    ResetIngestion,
    LoadRum,
    CreateRum,
    ResetRum,
    ToggleReveal,
}

impl App {
    fn new() -> Self {
        let settings = Config::from_env().map_err(|err| err.to_string());
        let status = settings
            .as_ref()
            .err()
            .map(|err| Status::Error(err.clone()));
        Self {
            name: String::new(),
            settings,
            tab: Tab::Users,
            busy: false,
            status,
            armed: None,
            reveal: false,
            users: Vec::new(),
            user_email: String::new(),
            user_password: String::new(),
            user_role: Role::Viewer,
            ingestion: None,
            rum: None,
        }
    }

    // One arm per message keeps the whole state machine readable in one place,
    // so the length is deliberate.
    #[allow(clippy::too_many_lines)]
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NameChanged(name) => {
                self.name = name;
                Task::none()
            }
            Message::CheckConnection => self.start(|client| {
                let streams = client.list_streams()?;
                Ok(Outcome::Connected {
                    streams: streams.len(),
                })
            }),
            Message::TabSelected(tab) => {
                self.tab = tab;
                self.armed = None;
                if tab == Tab::Users {
                    self.start(|client| users_outcome(&client, None))
                } else {
                    Task::none()
                }
            }
            Message::Finished(result) => {
                self.busy = false;
                match result {
                    Ok(Outcome::Connected { streams }) => {
                        self.status = Some(Status::Info(format!(
                            "Connected. {streams} stream(s) visible."
                        )));
                    }
                    Ok(Outcome::Users { users, note }) => {
                        let count = users.len();
                        self.users = users;
                        self.status = Some(Status::Info(
                            note.unwrap_or_else(|| format!("Loaded {count} user(s).")),
                        ));
                    }
                    Ok(Outcome::Ingestion { token, note }) => {
                        self.ingestion = Some(token);
                        self.status = note.map(Status::Info);
                    }
                    Ok(Outcome::Rum { token, note }) => {
                        self.rum = Some(token);
                        self.status = note.map(Status::Info);
                    }
                    Err(err) => self.status = Some(Status::Error(err)),
                }
                Task::none()
            }

            Message::RefreshUsers => self.start(|client| users_outcome(&client, None)),
            Message::UserEmailChanged(email) => {
                self.user_email = email;
                Task::none()
            }
            Message::UserPasswordChanged(password) => {
                self.user_password = password;
                Task::none()
            }
            Message::UserRoleSelected(role) => {
                self.user_role = role;
                Task::none()
            }
            Message::CreateUser => {
                let email = self.user_email.trim().to_owned();
                let password = std::mem::take(&mut self.user_password);
                if email.is_empty() || password.is_empty() {
                    self.status = Some(Status::Error(
                        "Enter an email and a password to create a user.".to_owned(),
                    ));
                    return Task::none();
                }
                let role = self.user_role;
                self.start(move |client| {
                    client.create_user(&NewUser {
                        email: &email,
                        password: &password,
                        role,
                        first_name: None,
                        last_name: None,
                    })?;
                    users_outcome(&client, Some(format!("Created {email} as {role}.")))
                })
            }
            Message::SetUserRole => {
                let email = self.user_email.trim().to_owned();
                if email.is_empty() {
                    self.status = Some(Status::Error("Enter the user's email first.".to_owned()));
                    return Task::none();
                }
                let role = self.user_role;
                self.start(move |client| {
                    client.set_user_role(&email, role)?;
                    users_outcome(&client, Some(format!("Set {email} to {role}.")))
                })
            }
            Message::RemoveUser => {
                let email = self.user_email.trim().to_owned();
                if email.is_empty() {
                    self.status = Some(Status::Error(
                        "Enter the email of the user to remove.".to_owned(),
                    ));
                    return Task::none();
                }
                if !self.confirm(Danger::RemoveUser, &format!("remove {email}")) {
                    return Task::none();
                }
                self.start(move |client| {
                    client.remove_user(&email)?;
                    users_outcome(&client, Some(format!("Removed {email}.")))
                })
            }

            Message::LoadIngestion => self.start(|client| {
                Ok(Outcome::Ingestion {
                    token: client.ingestion_token()?,
                    note: None,
                })
            }),
            Message::ResetIngestion => {
                if !self.confirm(Danger::ResetIngestion, "reset the ingestion passcode") {
                    return Task::none();
                }
                self.start(|client| {
                    Ok(Outcome::Ingestion {
                        token: client.reset_ingestion_token()?,
                        note: Some(
                            "Ingestion passcode reset. Update anything using the old one."
                                .to_owned(),
                        ),
                    })
                })
            }
            Message::LoadRum => self.start(|client| {
                Ok(Outcome::Rum {
                    token: client.rum_token()?,
                    note: None,
                })
            }),
            Message::CreateRum => self.start(|client| {
                Ok(Outcome::Rum {
                    token: client.create_rum_token()?,
                    note: Some("Created RUM token.".to_owned()),
                })
            }),
            Message::ResetRum => {
                if !self.confirm(Danger::ResetRum, "reset the RUM token") {
                    return Task::none();
                }
                self.start(|client| {
                    Ok(Outcome::Rum {
                        token: client.reset_rum_token()?,
                        note: Some(
                            "RUM token reset. Update anything using the old one.".to_owned(),
                        ),
                    })
                })
            }
            Message::ToggleReveal => {
                self.reveal = !self.reveal;
                Task::none()
            }
        }
    }

    /// First call arms the action and asks for a second click; the second call
    /// returns `true` and clears the arm.
    fn confirm(&mut self, danger: Danger, action: &str) -> bool {
        if self.armed == Some(danger) {
            self.armed = None;
            true
        } else {
            self.armed = Some(danger);
            self.status = Some(Status::Info(format!("Click again to {action}.")));
            false
        }
    }

    /// Runs `job` on a worker thread against the configured server.
    fn start(
        &mut self,
        job: impl FnOnce(Client) -> Result<Outcome, ApiError> + Send + 'static,
    ) -> Task<Message> {
        match &self.settings {
            Ok(config) => {
                self.busy = true;
                Task::perform(offload(config.clone(), job), Message::Finished)
            }
            Err(err) => {
                self.status = Some(Status::Error(err.clone()));
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let enabled = !self.busy;

        let greeting: Element<'_, Message> = match o2man_shared::greeting(&self.name) {
            Ok(greeting) => text(greeting).into(),
            Err(err) => danger_text(err.to_string()).into(),
        };

        let target: Element<'_, Message> = match &self.settings {
            Ok(config) => text(format!(
                "OpenObserve: {} (org: {}, user: {})",
                config.url(),
                config.org(),
                config.email()
            ))
            .into(),
            Err(err) => danger_text(err.clone()).into(),
        };

        let check = button("Check connection")
            .on_press_maybe((enabled && self.settings.is_ok()).then_some(Message::CheckConnection));

        let status: Element<'_, Message> = match &self.status {
            Some(Status::Info(message)) => text(message.clone()).into(),
            Some(Status::Error(message)) => danger_text(message.clone()).into(),
            None => text("").into(),
        };
        let working = if self.busy { "Working..." } else { "" };

        let tabs = row![
            tab_button("Users", Tab::Users, self.tab),
            tab_button("Tokens", Tab::Tokens, self.tab),
        ]
        .spacing(8);

        let body = match self.tab {
            Tab::Users => self.users_view(enabled),
            Tab::Tokens => self.tokens_view(enabled),
        };

        column![
            text("o2man").size(28),
            text_input("Name to greet", &self.name).on_input(Message::NameChanged),
            greeting,
            target,
            row![check, text(working)].spacing(12),
            status,
            tabs,
            body,
        ]
        .spacing(12)
        .padding(20)
        .into()
    }

    fn users_view(&self, enabled: bool) -> Element<'_, Message> {
        let mut list = column![].spacing(4);
        if self.users.is_empty() {
            list = list.push(text("No users loaded."));
        }
        for user in &self.users {
            list = list.push(text(format!("{}  ({})", user.email, user.role)));
        }

        let remove_label = if self.armed == Some(Danger::RemoveUser) {
            "Confirm remove"
        } else {
            "Remove user"
        };

        column![
            action_button("Refresh users", Message::RefreshUsers, enabled),
            scrollable(list).height(Length::Fixed(200.0)),
            text_input("Email", &self.user_email).on_input(Message::UserEmailChanged),
            text_input("Password (used when creating)", &self.user_password)
                .secure(true)
                .on_input(Message::UserPasswordChanged),
            pick_list(
                Role::ALL.to_vec(),
                Some(self.user_role),
                Message::UserRoleSelected,
            ),
            row![
                action_button("Create user", Message::CreateUser, enabled),
                action_button("Set role", Message::SetUserRole, enabled),
                action_button(remove_label, Message::RemoveUser, enabled),
            ]
            .spacing(8),
            text(
                "Custom roles are not supported by this server; \
                 choose one of the built-in roles."
            ),
        ]
        .spacing(10)
        .into()
    }

    fn tokens_view(&self, enabled: bool) -> Element<'_, Message> {
        let reset_ingestion = if self.armed == Some(Danger::ResetIngestion) {
            "Confirm reset passcode"
        } else {
            "Reset passcode"
        };
        let reset_rum = if self.armed == Some(Danger::ResetRum) {
            "Confirm reset RUM"
        } else {
            "Reset RUM token"
        };

        let ingestion_info: Element<'_, Message> = match &self.ingestion {
            Some(token) => column![
                text(format!("user: {}", token.user)),
                text(format!(
                    "passcode: {}",
                    masked(&token.passcode, self.reveal)
                )),
            ]
            .spacing(4)
            .into(),
            None => text("Not loaded.").into(),
        };

        let rum_info: Element<'_, Message> = match &self.rum {
            Some(token) => match &token.rum_token {
                Some(value) => column![
                    text(format!("user: {}", token.user)),
                    text(format!("rum_token: {}", masked(value, self.reveal))),
                ]
                .spacing(4)
                .into(),
                None => text(format!("user: {} (no RUM token yet)", token.user)).into(),
            },
            None => text("Not loaded.").into(),
        };

        let reveal_label = if self.reveal {
            "Hide token values"
        } else {
            "Reveal token values"
        };

        column![
            text("Ingestion passcode").size(18),
            row![
                action_button("Load", Message::LoadIngestion, enabled),
                action_button(reset_ingestion, Message::ResetIngestion, enabled),
            ]
            .spacing(8),
            ingestion_info,
            text("RUM token").size(18),
            row![
                action_button("Load", Message::LoadRum, enabled),
                action_button("Create", Message::CreateRum, enabled),
                action_button(reset_rum, Message::ResetRum, enabled),
            ]
            .spacing(8),
            rum_info,
            action_button(reveal_label, Message::ToggleReveal, true),
        ]
        .spacing(10)
        .into()
    }
}

/// Builds the users outcome: a fresh list, with an optional note for the status line.
fn users_outcome(client: &Client, note: Option<String>) -> Result<Outcome, ApiError> {
    let users = client.list_users()?;
    Ok(Outcome::Users { users, note })
}

fn action_button(label: &str, message: Message, enabled: bool) -> Element<'_, Message> {
    button(text(label))
        .on_press_maybe(enabled.then_some(message))
        .into()
}

fn tab_button(label: &str, tab: Tab, current: Tab) -> Element<'_, Message> {
    let label = if tab == current {
        format!("[{label}]")
    } else {
        label.to_owned()
    };
    button(text(label))
        .on_press(Message::TabSelected(tab))
        .into()
}

/// Hides a secret unless the user chose to reveal it.
fn masked(value: &str, reveal: bool) -> String {
    if reveal {
        value.to_owned()
    } else {
        "*".repeat(value.chars().count().clamp(8, 24))
    }
}

fn danger_text<'a>(content: String) -> iced::widget::Text<'a> {
    text(content).style(|theme: &Theme| text::Style {
        color: Some(theme.palette().danger),
    })
}

/// Runs a blocking `OpenObserve` job on a plain thread and returns its result.
async fn offload(
    config: Config,
    job: impl FnOnce(Client) -> Result<Outcome, ApiError> + Send + 'static,
) -> Result<Outcome, String> {
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let result = job(Client::new(config)).map_err(|err| err.to_string());
        // The receiver is only dropped if the app is closing; nothing to do.
        let _ = tx.send(result);
    });

    rx.await
        .unwrap_or_else(|_| Err("worker stopped unexpectedly".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings are an error, so no test can reach the network.
    fn app() -> App {
        App {
            name: String::new(),
            settings: Err("missing environment variable OPENOBSERVE_URL".to_owned()),
            tab: Tab::Users,
            busy: false,
            status: None,
            armed: None,
            reveal: false,
            users: Vec::new(),
            user_email: String::new(),
            user_password: String::new(),
            user_role: Role::Viewer,
            ingestion: None,
            rum: None,
        }
    }

    fn user(email: &str) -> User {
        User {
            email: email.to_owned(),
            first_name: None,
            last_name: None,
            role: "viewer".to_owned(),
            is_external: false,
            created_at: 0,
        }
    }

    #[test]
    fn name_changed_updates_state() {
        let mut app = app();
        let _ = app.update(Message::NameChanged("Ada".to_owned()));
        assert_eq!(app.name, "Ada");
    }

    #[test]
    fn create_user_requires_email_and_password() {
        let mut app = app();
        let _ = app.update(Message::CreateUser);
        assert!(matches!(app.status, Some(Status::Error(ref m)) if m.contains("email")));
    }

    #[test]
    fn destructive_action_needs_second_click() {
        let mut app = app();
        app.user_email = "gone@example.com".to_owned();

        let _ = app.update(Message::RemoveUser);
        assert_eq!(app.armed, Some(Danger::RemoveUser));

        // The second click clears the arm and proceeds to the settings check.
        let _ = app.update(Message::RemoveUser);
        assert_eq!(app.armed, None);
        assert!(matches!(app.status, Some(Status::Error(ref m)) if m.contains("OPENOBSERVE_URL")));
    }

    #[test]
    fn finished_users_replaces_list() {
        let mut app = app();
        app.busy = true;
        let _ = app.update(Message::Finished(Ok(Outcome::Users {
            users: vec![user("a@example.com"), user("b@example.com")],
            note: None,
        })));

        assert!(!app.busy);
        assert_eq!(app.users.len(), 2);
    }

    #[test]
    fn finished_error_is_shown_and_clears_busy() {
        let mut app = app();
        app.busy = true;
        let _ = app.update(Message::Finished(Err("HTTP 401".to_owned())));

        assert!(!app.busy);
        assert!(matches!(app.status, Some(Status::Error(ref m)) if m == "HTTP 401"));
    }

    #[test]
    fn masked_hides_values_until_revealed() {
        assert_eq!(masked("supersecretvalue", false), "*".repeat(16));
        assert_eq!(masked("supersecretvalue", true), "supersecretvalue");
    }
}
