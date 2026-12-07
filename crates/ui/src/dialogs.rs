//! The dialogs: connection form, import, guardrail confirmation, reviewing grid edits, SSH host
//! key.

use crate::ipc;
use crate::state::{Approved, Dialog, ui};
use leptos::prelude::*;
use treasury_core::config::{
    AuthMethod, ConnectionConfig, Endpoint, Engine, Environment, SecretSlot, SshAuth, SshConfig,
    SshHop, TlsMode,
};
use treasury_ipc::{ImportPreview, LiveView, Prepared, RowEdits, SavedQueryView, SecretInput};

/// The engines this version connects to.
const ENGINES: [Engine; 7] = [
    Engine::Postgres,
    Engine::MySql,
    Engine::MariaDb,
    Engine::SqlServer,
    Engine::MongoDb,
    Engine::Redis,
    Engine::Valkey,
];

fn is_redis(engine: Engine) -> bool {
    matches!(engine, Engine::Redis | Engine::Valkey)
}

/// `"host:port, host:port"` as hosts; `None` when one of them is not in that form.
fn host_list(text: &str) -> Option<Vec<(String, u16)>> {
    text.split(',')
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| {
            let (host, port) = h.rsplit_once(':')?;
            Some((host.trim().to_owned(), port.trim().parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()
        .filter(|l| !l.is_empty())
}

fn close() {
    ui().dialog.set(Dialog::None);
}

#[component]
pub fn Dialogs() -> impl IntoView {
    let state = ui();
    move || {
        match state.dialog.get() {
        Dialog::None => ().into_any(),
        Dialog::Connection(c) => view! { <ConnectionForm initial=*c /> }.into_any(),
        Dialog::Import { path, preview } => {
            view! { <ImportDialog path=path preview=preview /> }.into_any()
        }
        Dialog::Confirm {
            tab,
            connection,
            statement,
            prepared,
            step,
        } => view! {
            <ConfirmDialog tab=tab connection=connection statement=statement prepared=prepared step=step />
        }
        .into_any(),
        Dialog::SaveQuery { tab, query } => {
            view! { <SaveQueryDialog tab=tab query=query /> }.into_any()
        }
        Dialog::DeleteQuery(q) => view! { <DeleteQueryDialog query=q /> }.into_any(),
        Dialog::ClearHistory(id) => view! { <ClearHistoryDialog connection=id /> }.into_any(),
        Dialog::CloseTab {
            tab,
            unsaved_text,
            pending,
        } => view! { <CloseTabDialog tab=tab unsaved_text=unsaved_text pending=pending /> }
            .into_any(),
        Dialog::Settings => view! { <SettingsDialog /> }.into_any(),
        Dialog::About => view! { <AboutDialog /> }.into_any(),
        Dialog::Shortcuts => view! { <crate::shortcuts::ShortcutsDialog /> }.into_any(),
        Dialog::Value {
            result,
            set,
            row,
            column,
            name,
            type_name,
        } => view! {
            <crate::value::ValueDialog result=result set=set row=row column=column name=name type_name=type_name />
        }
        .into_any(),
        Dialog::Overview(id) => {
            view! { <crate::overview::OverviewDialog connection=id /> }.into_any()
        }
        Dialog::EndTransactions { connections, quit } => view! {
            <crate::tx::EndTransactionsDialog connections=connections quit=quit />
        }
        .into_any(),
        Dialog::Generate { connection, node } => {
            view! { <crate::generate::GenerateDialog connection=connection node=node /> }.into_any()
        }
        Dialog::Export { connection, node } => {
            view! { <crate::export::ExportDialog connection=connection node=node /> }.into_any()
        }
        Dialog::ImportRows { connection, node } => {
            view! { <crate::import_rows::ImportRowsDialog connection=connection node=node /> }
                .into_any()
        }
        Dialog::Palette => view! { <crate::palette::Palette /> }.into_any(),
        Dialog::ReviewEdits {
            result,
            set,
            statements,
            edits,
        } => view! {
            <ReviewDialog result=result set=set statements=statements edits=edits />
        }
        .into_any(),
        Dialog::HostKey(q) => {
            let answer = move |accept: bool| {
                let id = q.id;
                leptos::task::spawn_local(async move {
                    let _ = ipc::call::<_, ()>(
                        "host_key_answer",
                        &serde_json::json!({ "question": id, "accept": accept }),
                    )
                    .await;
                });
                close();
            };
            view! {
                <div class="backdrop">
                    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="hk-title">
                        <header id="hk-title">"Unknown SSH host"</header>
                        <div class="body">
                            <p>{format!("Treasury has not connected to {}:{} before. Check that this fingerprint is the server's before trusting it.", q.host, q.port)}</p>
                            <div class="fingerprint">{format!("{} {}", q.algorithm, q.fingerprint)}</div>
                        </div>
                        <footer>
                            <button class="btn" on:click=move |_| answer(false)>"Refuse"</button>
                            <button class="btn primary" on:click=move |_| answer(true)>"Trust and connect"</button>
                        </footer>
                    </div>
                </div>
            }.into_any()
        }
    }
    }
}

fn port_of(c: &ConnectionConfig) -> u16 {
    match &c.endpoint {
        Endpoint::Host { port, .. } => *port,
        _ => c.engine.default_port(),
    }
}

fn host_of(c: &ConnectionConfig) -> String {
    match &c.endpoint {
        Endpoint::Host { host, .. } => host.clone(),
        _ => String::new(),
    }
}

/// Which SSH host of a tunnel a part of the form edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hop {
    Target,
    Jump,
}

fn hop_of(c: &ConnectionConfig, hop: Hop) -> Option<&SshHop> {
    let ssh = c.ssh.as_ref()?;
    match hop {
        Hop::Target => Some(&ssh.target),
        Hop::Jump => ssh.jump.as_ref(),
    }
}

fn update_hop(c: &mut ConnectionConfig, hop: Hop, f: impl FnOnce(&mut SshHop)) {
    if let Some(ssh) = c.ssh.as_mut() {
        match hop {
            Hop::Target => f(&mut ssh.target),
            Hop::Jump => {
                if let Some(j) = ssh.jump.as_mut() {
                    f(j);
                }
            }
        }
    }
}

fn new_hop() -> SshHop {
    SshHop {
        host: String::new(),
        port: 22,
        user: String::new(),
        auth: SshAuth::KeyFile {
            path: std::path::PathBuf::new(),
        },
    }
}

/// A field holding a file's path, typed or picked with the system's file dialog.
fn file_field(
    id: &'static str,
    label: &'static str,
    get: impl Fn() -> Option<std::path::PathBuf> + Send + Sync + Copy + 'static,
    set: impl Fn(Option<std::path::PathBuf>) + Send + Sync + Copy + 'static,
) -> impl IntoView {
    let pick = move |_| {
        leptos::task::spawn_local(async move {
            if let Some(path) = ipc::pick_file(label).await {
                set(Some(path.into()));
            }
        });
    };
    view! {
        <div class="field">
            <label for=id>{label}</label>
            <div class="row-file">
                <input id=id autocomplete="off" spellcheck="false"
                    prop:value=move || get().map(|p| p.display().to_string()).unwrap_or_default()
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        set((!v.trim().is_empty()).then(|| v.trim().into()));
                    } />
                <button type="button" class="btn small" on:click=pick>"Choose…"</button>
            </div>
        </div>
    }
}

/// The fields of one SSH host: address, user, how to sign in, and the secret that takes.
fn hop_fields(
    cfg: RwSignal<ConnectionConfig>,
    hop: Hop,
    secret: RwSignal<String>,
    saved: [bool; 2],
) -> impl IntoView {
    let prefix = match hop {
        Hop::Target => "cf-ssh",
        Hop::Jump => "cf-jump",
    };
    let id = move |what: &str| format!("{prefix}-{what}");
    let get = move |f: fn(&SshHop) -> String| {
        move || cfg.with(|c| hop_of(c, hop).map(f).unwrap_or_default())
    };
    let auth = move || cfg.with(|c| hop_of(c, hop).map(|h| h.auth.clone()));
    let [saved_password, saved_passphrase] = saved;
    view! {
        <div class="field">
            <label for=id("host")>{if hop == Hop::Target { "SSH host and port" } else { "Jump host and port" }}</label>
            <div class="row2">
                <input id=id("host") autocomplete="off" prop:value=get(|h| h.host.clone())
                    on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| update_hop(c, hop, |h| h.host = v)); } />
                <input id=id("port") aria-label="SSH port" type="number" min="1" max="65535" prop:value=get(|h| h.port.to_string())
                    on:input=move |ev| { let p = event_target_value(&ev).parse().unwrap_or(0); cfg.update(|c| update_hop(c, hop, |h| h.port = p)); } />
            </div>
        </div>
        <div class="field">
            <label for=id("user")>"SSH user"</label>
            <input id=id("user") autocomplete="off" prop:value=get(|h| h.user.clone())
                on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| update_hop(c, hop, |h| h.user = v)); } />
        </div>
        <div class="field">
            <label for=id("auth")>"Sign in with"</label>
            <select id=id("auth") on:change=move |ev| {
                let a = match event_target_value(&ev).as_str() {
                    "Password" => SshAuth::Password,
                    "SSH agent" => SshAuth::Agent,
                    _ => SshAuth::KeyFile { path: std::path::PathBuf::new() },
                };
                cfg.update(|c| update_hop(c, hop, |h| h.auth = a));
            }>
                {["Key file", "Password", "SSH agent"].into_iter().map(|l| view! {
                    <option selected=move || matches!((l, auth()), ("Key file", Some(SshAuth::KeyFile { .. })) | ("Password", Some(SshAuth::Password)) | ("SSH agent", Some(SshAuth::Agent)))>{l}</option>
                }).collect_view()}
            </select>
        </div>
        <Show when=move || matches!(auth(), Some(SshAuth::KeyFile { .. }))>
            {file_field(
                if hop == Hop::Target { "cf-ssh-key" } else { "cf-jump-key" },
                "Private key",
                move || cfg.with(|c| match hop_of(c, hop).map(|h| &h.auth) {
                    Some(SshAuth::KeyFile { path }) if !path.as_os_str().is_empty() => Some(path.clone()),
                    _ => None,
                }),
                move |p| cfg.update(|c| update_hop(c, hop, |h| h.auth = SshAuth::KeyFile { path: p.unwrap_or_default() })),
            )}
        </Show>
        <Show when=move || !matches!(auth(), Some(SshAuth::Agent))>
            <div class="field">
                <label for=id("secret")>{move || if matches!(auth(), Some(SshAuth::Password)) { "SSH password" } else { "Key passphrase" }}</label>
                <input id=id("secret") type="password" autocomplete="new-password"
                    placeholder=move || {
                        let saved = if matches!(auth(), Some(SshAuth::Password)) { saved_password } else { saved_passphrase };
                        if saved { "Saved; leave empty to keep it" } else { "" }
                    }
                    prop:value=move || secret.get() on:input=move |ev| secret.set(event_target_value(&ev)) />
            </div>
        </Show>
    }
}

/// The sign-in methods `engine` offers in this version, by label.
fn auth_choices(engine: Engine) -> &'static [(&'static str, AuthMethod)] {
    match engine {
        Engine::SqlServer => &[("Password", AuthMethod::Password)],
        Engine::Redis | Engine::Valkey => &[
            ("Password", AuthMethod::Password),
            ("None", AuthMethod::None),
        ],
        Engine::MongoDb => &[
            ("Password", AuthMethod::Password),
            ("Client certificate", AuthMethod::ClientCertificate),
            ("None", AuthMethod::None),
        ],
        _ => &[
            ("Password", AuthMethod::Password),
            ("Client certificate", AuthMethod::ClientCertificate),
        ],
    }
}

#[component]
fn ConnectionForm(initial: ConnectionConfig) -> impl IntoView {
    let state = ui();
    let existing = state
        .connections
        .with_untracked(|l| l.iter().any(|c| c.config.id == initial.id));
    let saved_slots = state.connections.with_untracked(|l| {
        l.iter()
            .find(|c| c.config.id == initial.id)
            .map(|c| c.secrets.clone())
            .unwrap_or_default()
    });
    let saved = move |slot: SecretSlot| saved_slots.contains(&slot);
    let has_password = saved(SecretSlot::Password);
    let saved_key = saved(SecretSlot::KeyPassphrase);
    let saved_ssh = [
        saved(SecretSlot::SshPassword),
        saved(SecretSlot::SshKeyPassphrase),
    ];
    let saved_jump = [
        saved(SecretSlot::JumpPassword),
        saved(SecretSlot::JumpKeyPassphrase),
    ];
    let ssh_open = initial.ssh.is_some();
    let certs_open = initial.tls.ca_file.is_some() || initial.tls.client_cert.is_some();
    // Sentinel: the addresses as typed, made hosts when the form is saved.
    let sentinels = RwSignal::new(match &initial.endpoint {
        Endpoint::Hosts { hosts } => hosts
            .iter()
            .map(|(h, p)| format!("{h}:{p}"))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    });
    let cfg = RwSignal::new(initial);
    // Redis topology: one server, through Sentinel, or a cluster; the last two take host lists.
    let mode = move || {
        cfg.with(|c| {
            is_redis(c.engine)
                .then(|| c.options.get("mode").cloned())
                .flatten()
        })
    };
    let sentinel = move || mode().as_deref() == Some("sentinel");
    let listed = move || matches!(mode().as_deref(), Some("sentinel" | "cluster"));
    let password = RwSignal::new(String::new());
    let key_passphrase = RwSignal::new(String::new());
    let ssh_secret = RwSignal::new(String::new());
    let jump_secret = RwSignal::new(String::new());
    let confirm_delete = RwSignal::new(false);
    let uri = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);

    let paste = move |text: String| {
        uri.set(text.clone());
        match treasury_core::uri::parse(&text) {
            Ok(p) => {
                cfg.update(|c| {
                    if let Some(e) = p.engine {
                        c.engine = e;
                    }
                    if let Some(ep) = p.endpoint.clone() {
                        c.endpoint = ep;
                    }
                    if p.database.is_some() {
                        c.database = p.database.clone();
                    }
                    if p.user.is_some() {
                        c.user = p.user.clone();
                    }
                    if let Some(m) = p.tls {
                        c.tls.mode = m;
                    }
                    c.tls.accept_invalid = p.accept_invalid_certs;
                    for (k, v) in &p.options {
                        c.options.insert(k.clone(), v.clone());
                    }
                });
                if let Some(pw) = &p.password {
                    use secrecy::ExposeSecret;
                    password.set(pw.expose_secret().to_owned());
                }
                error.set(None);
            }
            Err(e) => error.set(Some(e.to_string())),
        }
    };

    let save = move |connect: bool| {
        let mut c = cfg.get_untracked();
        if listed() {
            match host_list(&sentinels.get_untracked()) {
                Some(hosts) => c.endpoint = Endpoint::Hosts { hosts },
                None => {
                    error.set(Some(
                        "Enter the hosts as host:port, separated by commas.".into(),
                    ));
                    return;
                }
            }
        }
        if c.name.trim().is_empty() {
            c.name = match &c.endpoint {
                Endpoint::Host { host, .. } => match &c.database {
                    Some(db) => format!("{host}/{db}"),
                    None => host.clone(),
                },
                _ => c.engine.display_name().to_owned(),
            };
        }
        if let Err(e) = c.validate() {
            error.set(Some(e.to_string()));
            return;
        }
        // Each secret the settings use, as typed; an empty one keeps what is saved.
        let mut secrets = vec![SecretInput {
            slot: SecretSlot::Password,
            value: password.get_untracked(),
        }];
        if c.tls.client_key.is_some() {
            secrets.push(SecretInput {
                slot: SecretSlot::KeyPassphrase,
                value: key_passphrase.get_untracked(),
            });
        }
        if let Some(ssh) = &c.ssh {
            let slot = |auth: &SshAuth, password: SecretSlot, passphrase: SecretSlot| match auth {
                SshAuth::Password => Some(password),
                SshAuth::KeyFile { .. } => Some(passphrase),
                SshAuth::Agent => None,
            };
            if let Some(s) = slot(
                &ssh.target.auth,
                SecretSlot::SshPassword,
                SecretSlot::SshKeyPassphrase,
            ) {
                secrets.push(SecretInput {
                    slot: s,
                    value: ssh_secret.get_untracked(),
                });
            }
            if let Some(s) = ssh.jump.as_ref().and_then(|j| {
                slot(
                    &j.auth,
                    SecretSlot::JumpPassword,
                    SecretSlot::JumpKeyPassphrase,
                )
            }) {
                secrets.push(SecretInput {
                    slot: s,
                    value: jump_secret.get_untracked(),
                });
            }
        }
        let id = c.id.clone();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, ()>(
                "save_connection",
                &serde_json::json!({ "config": c, "secrets": secrets }),
            )
            .await
            {
                Ok(()) => {
                    state.reload_connections();
                    close();
                    // Reconnect with the new settings.
                    state.live.update(|m| {
                        m.remove(&id);
                    });
                    if connect {
                        crate::sidebar::open(id);
                    }
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    let delete = move |_| {
        let id = cfg.get_untracked().id;
        leptos::task::spawn_local(async move {
            match ipc::call::<_, ()>("delete_connection", &serde_json::json!({ "id": id })).await {
                Ok(()) => {
                    crate::tabs::close_all_of(&id);
                    if state.active.get_untracked().as_ref() == Some(&id) {
                        state.active.set(None);
                    }
                    state.reload_connections();
                    close();
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };

    view! {
        <div class="backdrop">
            <form class="dialog" role="dialog" aria-modal="true" aria-labelledby="cf-title"
                on:submit=move |ev| { ev.prevent_default(); save(true); }>
                <header id="cf-title">{if existing { "Edit connection" } else { "Add connection" }}</header>
                <div class="body">
                    <div class="field">
                        <label for="cf-uri">"Connection string"</label>
                        <input id="cf-uri" placeholder="postgres://user@host:5432/db" prop:value=move || uri.get()
                            on:change=move |ev| paste(event_target_value(&ev)) />
                    </div>
                    <div class="field">
                        <label for="cf-engine">"Engine"</label>
                        <select id="cf-engine" on:change=move |ev| {
                            let v = event_target_value(&ev);
                            if let Some(e) = ENGINES.iter().find(|e| e.display_name() == v) {
                                cfg.update(|c| {
                                    let host = host_of(c);
                                    c.engine = *e;
                                    c.endpoint = Endpoint::Host { host, port: e.default_port() };
                                });
                            }
                        }>
                            {ENGINES.iter().map(|e| view! {
                                <option selected=move || cfg.with(|c| c.engine == *e)>{e.display_name()}</option>
                            }).collect_view()}
                        </select>
                    </div>
                    {move || cfg.with(|c| is_redis(c.engine)).then(|| view! {
                        <div class="field">
                            <label for="cf-topology">"Servers"</label>
                            <select id="cf-topology" on:change=move |ev| {
                                let chosen = match event_target_value(&ev).as_str() {
                                    "Through Sentinel" => Some("sentinel"),
                                    "A cluster" => Some("cluster"),
                                    _ => None,
                                };
                                cfg.update(|c| match chosen {
                                    Some(m) => {
                                        c.options.insert("mode".into(), m.into());
                                        if m == "cluster" {
                                            c.options.remove("master_name");
                                        }
                                    }
                                    None => {
                                        c.options.remove("mode");
                                        c.options.remove("master_name");
                                        if !matches!(c.endpoint, Endpoint::Host { .. }) {
                                            c.endpoint = Endpoint::Host { host: String::new(), port: c.engine.default_port() };
                                        }
                                    }
                                });
                            }>
                                <option selected=move || mode().is_none()>"One server"</option>
                                <option selected=sentinel>"Through Sentinel"</option>
                                <option selected=move || mode().as_deref() == Some("cluster")>"A cluster"</option>
                            </select>
                        </div>
                    })}
                    <Show when=listed>
                        <div class="field">
                            <label for="cf-sentinels">{move || if sentinel() { "Sentinels" } else { "Nodes" }}</label>
                            <input id="cf-sentinels" autocomplete="off"
                                placeholder=move || if sentinel() { "host:26379, host2:26379" } else { "Any of its nodes: host:6379, host2:6379" }
                                prop:value=move || sentinels.get() on:input=move |ev| sentinels.set(event_target_value(&ev)) />
                        </div>
                    </Show>
                    <Show when=sentinel>
                        <div class="field">
                            <label for="cf-master">"Master name"</label>
                            <input id="cf-master" autocomplete="off" placeholder="As the Sentinels know it"
                                prop:value=move || cfg.with(|c| c.options.get("master_name").cloned().unwrap_or_default())
                                on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| { c.options.insert("master_name".into(), v.trim().to_owned()); }); } />
                        </div>
                    </Show>
                    <div class="field" hidden=listed>
                        <label for="cf-host">"Host and port"</label>
                        <div class="row2">
                            <input id="cf-host" required=move || !listed() prop:value=move || cfg.with(host_of)
                                on:input=move |ev| cfg.update(|c| c.endpoint = Endpoint::Host { host: event_target_value(&ev), port: port_of(c) }) />
                            <input aria-label="Port" type="number" min="1" max="65535" prop:value=move || cfg.with(port_of).to_string()
                                on:input=move |ev| {
                                    let p = event_target_value(&ev).parse().unwrap_or(0);
                                    cfg.update(|c| c.endpoint = Endpoint::Host { host: host_of(c), port: p });
                                } />
                        </div>
                    </div>
                    <div class="field">
                        <label for="cf-db">"Database"</label>
                        <input id="cf-db" prop:value=move || cfg.with(|c| c.database.clone().unwrap_or_default())
                            on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| c.database = (!v.is_empty()).then_some(v)); } />
                    </div>
                    <div class="field">
                        <label for="cf-user">"User"</label>
                        <input id="cf-user" autocomplete="off" prop:value=move || cfg.with(|c| c.user.clone().unwrap_or_default())
                            on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| c.user = (!v.is_empty()).then_some(v)); } />
                    </div>
                    <div class="field">
                        <label for="cf-auth">"Sign in with"</label>
                        <select id="cf-auth" on:change=move |ev| {
                            let v = event_target_value(&ev);
                            cfg.update(|c| if let Some((_, a)) = auth_choices(c.engine).iter().find(|(l, _)| *l == v) {
                                c.auth = a.clone();
                            });
                        }>
                            {move || auth_choices(cfg.with(|c| c.engine)).iter().map(|(l, a)| {
                                let a = a.clone();
                                view! { <option selected=move || cfg.with(|c| c.auth == a)>{*l}</option> }
                            }).collect_view()}
                        </select>
                    </div>
                    <Show when=move || cfg.with(|c| c.auth == AuthMethod::Password)>
                        <div class="field">
                            <label for="cf-pw">"Password"</label>
                            <input id="cf-pw" type="password" autocomplete="new-password"
                                placeholder=if has_password { "Saved; leave empty to keep it" } else { "" }
                                prop:value=move || password.get() on:input=move |ev| password.set(event_target_value(&ev)) />
                        </div>
                    </Show>
                    <div class="field">
                        <label for="cf-name">"Name"</label>
                        <input id="cf-name" placeholder="Shown in the list" prop:value=move || cfg.with(|c| c.name.clone())
                            on:input=move |ev| cfg.update(|c| c.name = event_target_value(&ev)) />
                    </div>
                    <div class="field">
                        <label for="cf-env">"Environment"</label>
                        <select id="cf-env" on:change=move |ev| {
                            let env = match event_target_value(&ev).as_str() {
                                "Local" => Environment::Local,
                                "Staging" => Environment::Staging,
                                "Production" => Environment::Production,
                                _ => Environment::Development,
                            };
                            cfg.update(|c| c.environment = env);
                        }>
                            {[("Local", Environment::Local), ("Development", Environment::Development), ("Staging", Environment::Staging), ("Production", Environment::Production)]
                                .into_iter().map(|(l, e)| view! { <option selected=move || cfg.with(|c| c.environment == e)>{l}</option> }).collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <label for="cf-tls">"TLS"</label>
                        <select id="cf-tls" on:change=move |ev| {
                            let m = match event_target_value(&ev).as_str() {
                                "Off" => TlsMode::Disable,
                                "When offered" => TlsMode::Prefer,
                                _ => TlsMode::Require,
                            };
                            cfg.update(|c| c.tls.mode = m);
                        }>
                            {[("Required, certificate checked", TlsMode::Require), ("When offered", TlsMode::Prefer), ("Off", TlsMode::Disable)]
                                .into_iter().map(|(l, m)| view! { <option selected=move || cfg.with(|c| c.tls.mode == m)>{l}</option> }).collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <span></span>
                        <label><input type="checkbox" prop:checked=move || cfg.with(|c| c.tls.accept_invalid)
                            on:change=move |ev| cfg.update(|c| c.tls.accept_invalid = event_target_checked(&ev)) />" Accept invalid certificates"</label>
                    </div>
                    <details class="more certs" open=certs_open>
                        <summary>"Certificates"</summary>
                        <div class="more-body">
                        {file_field("cf-ca", "CA certificate", move || cfg.with(|c| c.tls.ca_file.clone()), move |p| cfg.update(|c| c.tls.ca_file = p))}
                        {file_field("cf-cert", "Client certificate", move || cfg.with(|c| c.tls.client_cert.clone()), move |p| cfg.update(|c| c.tls.client_cert = p))}
                        {file_field("cf-key", "Client key", move || cfg.with(|c| c.tls.client_key.clone()), move |p| cfg.update(|c| c.tls.client_key = p))}
                        <Show when=move || cfg.with(|c| c.tls.client_key.is_some())>
                            <div class="field">
                                <label for="cf-key-pass">"Key passphrase"</label>
                                <input id="cf-key-pass" type="password" autocomplete="new-password"
                                    placeholder=if saved_key { "Saved; leave empty to keep it" } else { "Only if the key has one" }
                                    prop:value=move || key_passphrase.get() on:input=move |ev| key_passphrase.set(event_target_value(&ev)) />
                            </div>
                        </Show>
                        <div class="field">
                            <label for="cf-server-name">"Server name"</label>
                            <input id="cf-server-name" autocomplete="off" placeholder="Checked in the certificate instead of the host"
                                prop:value=move || cfg.with(|c| c.tls.server_name.clone().unwrap_or_default())
                                on:input=move |ev| { let v = event_target_value(&ev); cfg.update(|c| c.tls.server_name = (!v.trim().is_empty()).then(|| v.trim().to_owned())); } />
                        </div>
                        </div>
                    </details>
                    <details class="more ssh" open=ssh_open>
                        <summary>"SSH tunnel"</summary>
                        <div class="more-body">
                        <div class="field">
                            <span></span>
                            <label><input type="checkbox" id="cf-ssh-on" prop:checked=move || cfg.with(|c| c.ssh.is_some())
                                on:change=move |ev| {
                                    let on = event_target_checked(&ev);
                                    cfg.update(|c| c.ssh = on.then(|| SshConfig { target: new_hop(), jump: None }));
                                } />" Connect through an SSH tunnel"</label>
                        </div>
                        <Show when=move || cfg.with(|c| c.ssh.is_some())>
                            {hop_fields(cfg, Hop::Target, ssh_secret, saved_ssh)}
                            <div class="field">
                                <span></span>
                                <label><input type="checkbox" id="cf-jump-on" prop:checked=move || cfg.with(|c| c.ssh.as_ref().is_some_and(|s| s.jump.is_some()))
                                    on:change=move |ev| {
                                        let on = event_target_checked(&ev);
                                        cfg.update(|c| if let Some(s) = c.ssh.as_mut() { s.jump = on.then(new_hop); });
                                    } />" Through a jump host first"</label>
                            </div>
                            <Show when=move || cfg.with(|c| c.ssh.as_ref().is_some_and(|s| s.jump.is_some()))>
                                {hop_fields(cfg, Hop::Jump, jump_secret, saved_jump)}
                            </Show>
                            <p class="detail">"The host and port above are the database as the SSH host reaches it."</p>
                        </Show>
                        </div>
                    </details>
                    <div class="field">
                        <span></span>
                        <label><input type="checkbox" prop:checked=move || cfg.with(|c| c.read_only)
                            on:change=move |ev| cfg.update(|c| c.read_only = event_target_checked(&ev)) />" Open read-only"</label>
                    </div>
                    <Show when=move || cfg.with(|c| c.engine.family() == treasury_core::config::Family::Relational)>
                        <div class="field">
                            <span></span>
                            <label><input type="checkbox" id="cf-manual-commit" prop:checked=move || cfg.with(|c| c.manual_commit)
                                on:change=move |ev| cfg.update(|c| c.manual_commit = event_target_checked(&ev)) />" Commit manually: changes wait for Commit"</label>
                        </div>
                    </Show>
                    <div class="field">
                        <span></span>
                        // Until it is changed, production connections keep none and others do.
                        <label><input type="checkbox" id="cf-history" prop:checked=move || cfg.with(|c| c.records_history())
                            on:change=move |ev| cfg.update(|c| c.history = Some(event_target_checked(&ev))) />" Keep a history of statements run"</label>
                    </div>
                    <Show when=move || cfg.with(|c| c.tls.accept_invalid)>
                        <div class="note warn">"Certificates will not be checked, so anyone between you and the server could read and change the traffic."</div>
                    </Show>
                    <Show when=move || cfg.with(|c| c.environment == Environment::Production)>
                        <div class="note">"Production connections open read-only. Writes need \"Unlock writes\", and destructive statements need the connection name typed."</div>
                    </Show>
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <Show when=move || confirm_delete.get()>
                    <div class="note danger dialog-alert" role="alert">{move || format!(
                        "Delete \"{}\"? Its saved passwords, tabs and history go with it. This cannot be undone.",
                        cfg.with(|c| c.name.clone())
                    )}</div>
                </Show>
                <footer>
                    {existing.then(|| view! {
                        <Show when=move || confirm_delete.get() fallback=move || view! {
                            <button type="button" class="btn danger delete-connection" style:margin-inline-end="auto" on:click=move |_| confirm_delete.set(true)>"Delete"</button>
                        }>
                            <button type="button" class="btn" on:click=move |_| confirm_delete.set(false)>"Keep it"</button>
                            <button type="button" class="btn danger confirm-delete" style:margin-inline-end="auto" on:click=delete>"Delete connection"</button>
                        </Show>
                    })}
                    <button type="button" class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button type="button" class="btn" on:click=move |_| save(false)>"Save"</button>
                    <button type="submit" class="btn primary">"Save and connect"</button>
                </footer>
            </form>
        </div>
    }
}

#[component]
fn ImportDialog(path: String, preview: ImportPreview) -> impl IntoView {
    let state = ui();
    let chosen = RwSignal::new(preview.items.iter().map(|i| i.index).collect::<Vec<_>>());
    let error = RwSignal::new(None::<String>);
    let count = preview.items.len();
    let apply = move |_| {
        let path = path.clone();
        let indices = chosen.get_untracked();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, usize>(
                "import_apply",
                &serde_json::json!({ "path": path, "indices": indices }),
            )
            .await
            {
                Ok(n) => {
                    state.reload_connections();
                    state.notice.set(Some(format!(
                        "Imported {n} connection{}.",
                        if n == 1 { "" } else { "s" }
                    )));
                    close();
                }
                Err(e) => error.set(Some(e.to_string())),
            }
        });
    };
    view! {
        <div class="backdrop">
            <div class="dialog wide" role="dialog" aria-modal="true" aria-labelledby="imp-title">
                <header id="imp-title">{format!("Import from {}", preview.source)}</header>
                <div class="body">
                    <p class="detail">{format!("{count} connection{} found. Passwords come along where the file has them and go to your keychain.", if count == 1 { "" } else { "s" })}</p>
                    <div class="import-list">
                        {preview.items.iter().map(|i| {
                            let idx = i.index;
                            view! {
                                <label>
                                    <input type="checkbox" prop:checked=move || chosen.with(|c| c.contains(&idx))
                                        on:change=move |ev| {
                                            let on = event_target_checked(&ev);
                                            chosen.update(|c| { c.retain(|x| *x != idx); if on { c.push(idx); } });
                                        } />
                                    <span>
                                        <div>{i.name.clone()}</div>
                                        <div class="sub">{format!("{} · {}{}", i.engine.display_name(), i.endpoint,
                                            i.database.clone().map(|d| format!(" · {d}")).unwrap_or_default())}</div>
                                        {i.notes.iter().map(|n| view! { <div class="sub">{n.clone()}</div> }).collect_view()}
                                    </span>
                                    <span class="sub">{match i.secrets { 0 => "no password".to_owned(), 1 => "1 secret".to_owned(), n => format!("{n} secrets") }}</span>
                                </label>
                            }
                        }).collect_view()}
                    </div>
                    {(!preview.skipped.is_empty()).then(|| view! {
                        <div class="note">
                            <strong>"Not imported"</strong>
                            {preview.skipped.iter().map(|(n, why)| view! { <div>{format!("{n}: {why}")}</div> }).collect_view()}
                        </div>
                    })}
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <button class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button class="btn primary" on:click=apply disabled=move || chosen.with(Vec::is_empty)>
                        {move || format!("Import {}", chosen.with(Vec::len))}
                    </button>
                </footer>
            </div>
        </div>
    }
}

#[component]
fn ConfirmDialog(
    tab: String,
    connection: treasury_core::config::ConnectionId,
    statement: String,
    prepared: Prepared,
    step: Option<(usize, usize)>,
) -> impl IntoView {
    let state = ui();
    let typed = RwSignal::new(String::new());
    let name = state.connections.with_untracked(|l| {
        l.iter()
            .find(|c| c.config.id == connection)
            .map(|c| c.config.name.clone())
            .unwrap_or_default()
    });
    let needs_name = prepared.name_required.is_some();
    let needs_yes = prepared.confirm.is_some();
    let refused = prepared.refused.clone();
    let read_only_refusal = refused
        .as_ref()
        .is_some_and(|r| r.contains("Unlock writes"));
    let expected = name.clone();
    let ready = move || !needs_name || typed.get().trim() == expected.trim();
    let token = prepared.token;
    let class = prepared.class;
    let enters = prepared.enters.clone();
    let (conn_run, stmt_run) = (connection.clone(), statement.clone());
    // Anything but running the statement stops a script it is part of.
    let (stop_tab, stop_unlock) = (tab.clone(), tab.clone());
    let cancel = move |_| {
        crate::editor::stop_script(&stop_tab);
        close();
    };
    let go = move |_| {
        state.approved.set(Some(Approved {
            tab: tab.clone(),
            connection: conn_run.clone(),
            statement: stmt_run.clone(),
            token,
            typed_name: needs_name.then(|| typed.get_untracked()),
            confirmed: needs_yes,
            class,
            enters: enters.clone(),
        }));
        close();
    };
    let unlock = move |_| {
        crate::editor::stop_script(&stop_unlock);
        let id = connection.clone();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, LiveView>("unlock_writes", &serde_json::json!({ "id": id })).await
            {
                Ok(l) => {
                    state.live.update(|m| {
                        m.insert(id, l);
                    });
                    state.notice.set(Some(
                        "Writes unlocked for 15 minutes. Run the statement again.".into(),
                    ));
                }
                Err(e) => state.notice.set(Some(e.to_string())),
            }
            close();
        });
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="gd-title">
                <header id="gd-title">{if refused.is_some() { "This statement cannot run" } else { "Check before it runs" }}</header>
                <div class="body">
                    {step.map(|(n, total)| view! {
                        <p class="detail">{format!("Statement {n} of {total}. Cancelling stops the ones after it.")}</p>
                    })}
                    <code class="fingerprint">{prepared.summary.clone()}</code>
                    {refused.clone().map(|r| view! { <div class="note danger">{r}</div> })}
                    {prepared.count.map(|n| view! {
                        <div class="note warn">{format!("It changes {n} row{} on {name}.", if n == 1 { "" } else { "s" })}</div>
                    })}
                    {prepared.confirm.clone().map(|why| view! {
                        <div class="note danger confirm-why">{why}</div>
                        <p class="detail">{format!("It runs on {name}. There is no undo outside a transaction.")}</p>
                    })}
                    {prepared.name_required.clone().map(|why| view! {
                        <div class="note danger">{why}</div>
                        <div class="field">
                            <label for="gd-name">"Type the connection name"</label>
                            <input id="gd-name" autocomplete="off" prop:value=move || typed.get()
                                on:input=move |ev| typed.set(event_target_value(&ev)) />
                        </div>
                    })}
                </div>
                <footer>
                    <button class="btn" on:click=cancel>"Cancel"</button>
                    {if refused.is_some() {
                        read_only_refusal.then(|| view! { <button class="btn primary" on:click=unlock>"Unlock writes for 15 minutes"</button> }).into_any()
                    } else {
                        view! { <button class="btn primary" class:danger={needs_name || needs_yes} on:click=go disabled=move || !ready()>"Run it"</button> }.into_any()
                    }}
                </footer>
            </div>
        </div>
    }
}

/// What a save changed: `rows` rows, and the key's expiry when `expiry`.
fn saved_text(rows: u64, expiry: bool) -> String {
    match (rows, expiry) {
        (0, true) => "Saved. The key's expiry changed.".to_owned(),
        (1, false) => "Saved. 1 row changed.".to_owned(),
        (1, true) => "Saved. 1 row and the key's expiry changed.".to_owned(),
        (n, false) => format!("Saved. {} rows changed.", crate::grid::thousands(n)),
        (n, true) => format!(
            "Saved. {} rows and the key's expiry changed.",
            crate::grid::thousands(n)
        ),
    }
}

#[component]
fn ReviewDialog(
    result: u64,
    set: usize,
    statements: Vec<String>,
    edits: RowEdits,
) -> impl IntoView {
    let state = ui();
    let error = RwSignal::new(None::<String>);
    let saving = RwSignal::new(false);
    let save = move |_| {
        let edits = edits.clone();
        let expiry = edits.expire.is_some();
        saving.set(true);
        leptos::task::spawn_local(async move {
            match ipc::call::<_, u64>(
                "edit_apply",
                &serde_json::json!({ "result": result, "set": set, "edits": edits }),
            )
            .await
            {
                Ok(n) => {
                    // In manual commit mode the edits wait in the transaction.
                    let waiting = state.active.get_untracked().filter(|id| {
                        state.live.with_untracked(|m| {
                            m.get(id).is_some_and(|l| {
                                l.capabilities.transactions && l.transaction.manual
                            })
                        })
                    });
                    let mut text = saved_text(n, expiry);
                    if waiting.is_some() {
                        text.push_str(" The changes wait for Commit.");
                    }
                    state.notice.set(Some(text));
                    state.saved.set(Some(result));
                    if let Some(id) = state.active.get_untracked() {
                        crate::tx::refresh(id);
                    }
                    close();
                }
                Err(e) => {
                    saving.set(false);
                    error.set(Some(e.to_string()));
                }
            }
        });
    };
    view! {
        <div class="backdrop">
            <div class="dialog wide" role="dialog" aria-modal="true" aria-labelledby="rv-title">
                <header id="rv-title">"Review changes"</header>
                <div class="body">
                    <p class="detail">{format!(
                        "{} run in one transaction: all of them are saved, or none.",
                        if statements.len() == 1 { "This statement will".to_owned() } else { format!("These {} statements will", statements.len()) }
                    )}</p>
                    <pre class="statements">{statements.join("\n")}</pre>
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <button class="btn" on:click=move |_| close()>"Keep editing"</button>
                    <button class="btn primary" on:click=save disabled=move || saving.get()>"Save changes"</button>
                </footer>
            </div>
        </div>
    }
}

/// Saving a tab as a new query, or renaming and moving a saved one (with deleting it).
#[component]
fn SaveQueryDialog(tab: Option<String>, query: Option<SavedQueryView>) -> impl IntoView {
    let state = ui();
    let existing = query.clone();
    let name = RwSignal::new(query.as_ref().map(|q| q.name.clone()).unwrap_or_else(|| {
        tab.as_deref()
            .and_then(|t| {
                state
                    .tabs
                    .with_untracked(|all| all.iter().find(|x| x.id == t).map(|x| x.title.clone()))
            })
            .filter(|t| !t.starts_with("Query "))
            .unwrap_or_default()
    }));
    let folder = RwSignal::new(query.as_ref().map(|q| q.folder.clone()).unwrap_or_default());
    let everywhere = RwSignal::new(query.as_ref().is_some_and(|q| q.connection.is_none()));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let connection = tab
        .as_deref()
        .and_then(|t| {
            state
                .tabs
                .with_untracked(|all| all.iter().find(|x| x.id == t).map(|x| x.connection.clone()))
        })
        .or_else(|| query.as_ref().and_then(|q| q.connection.clone()))
        .or_else(|| state.active.get_untracked());
    let tab_for_save = tab.clone();
    let save = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        busy.set(true);
        let id = existing.as_ref().map(|q| q.id.clone());
        let renaming = id.is_some();
        let text = tab_for_save.as_deref().map(crate::tabs::text_of);
        let args = serde_json::json!({
            "id": id,
            "name": name.get_untracked(),
            "folder": folder.get_untracked(),
            "connection": if everywhere.get_untracked() { None } else { connection.clone() },
            // A rename keeps the saved text.
            "text": if renaming { None } else { text },
        });
        let tab = tab_for_save.clone();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, SavedQueryView>("save_query", &args).await {
                Ok(q) => {
                    match (&tab, renaming) {
                        (Some(t), false) => crate::tabs::link(t, &q),
                        _ => crate::tabs::renamed(&q),
                    }
                    state.notice.set(Some(format!("Saved \"{}\".", q.name)));
                    close();
                }
                Err(e) => {
                    busy.set(false);
                    error.set(Some(e.to_string()));
                }
            }
        });
    };
    let delete = query.clone().map(|q| {
        view! {
            <button type="button" class="btn danger delete-query" on:click=move |_| state.dialog.set(Dialog::DeleteQuery(q.clone()))>"Delete"</button>
        }
    });
    view! {
        <div class="backdrop">
            <form class="dialog" role="dialog" aria-modal="true" aria-labelledby="sq-title" on:submit=save>
                <header id="sq-title">{if query.is_some() { "Saved query" } else { "Save query" }}</header>
                <div class="body">
                    <div class="field">
                        <label for="sq-name">"Name"</label>
                        <input id="sq-name" autocomplete="off" prop:value=move || name.get()
                            on:input=move |ev| name.set(event_target_value(&ev)) />
                    </div>
                    <div class="field">
                        <label for="sq-folder">"Folder"</label>
                        <input id="sq-folder" autocomplete="off" placeholder="reports/monthly" prop:value=move || folder.get()
                            on:input=move |ev| folder.set(event_target_value(&ev)) />
                    </div>
                    <div class="field">
                        <span></span>
                        <label><input type="checkbox" id="sq-everywhere" prop:checked=move || everywhere.get()
                            on:change=move |ev| everywhere.set(event_target_checked(&ev)) />" Show on every connection"</label>
                    </div>
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    {delete}
                    <button type="button" class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button type="submit" class="btn primary" disabled=move || busy.get() || name.get().trim().is_empty()>"Save"</button>
                </footer>
            </form>
        </div>
    }
}

#[component]
fn DeleteQueryDialog(query: SavedQueryView) -> impl IntoView {
    let state = ui();
    let q = query.clone();
    let delete = move |_| {
        let q = q.clone();
        leptos::task::spawn_local(async move {
            match ipc::call::<_, ()>("delete_saved_query", &serde_json::json!({ "id": q.id })).await
            {
                Ok(()) => {
                    crate::tabs::unlink(&q.id);
                    state.notice.set(Some(format!("Deleted \"{}\".", q.name)));
                }
                Err(e) => state.notice.set(Some(e.to_string())),
            }
            close();
        });
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="dq-title">
                <header id="dq-title">"Delete saved query"</header>
                <div class="body">
                    <p>{format!("Delete \"{}\"? This cannot be undone. Tabs that show it keep their text.", query.name)}</p>
                </div>
                <footer>
                    <button class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button class="btn danger" on:click=delete>"Delete saved query"</button>
                </footer>
            </div>
        </div>
    }
}

#[component]
fn ClearHistoryDialog(connection: treasury_core::config::ConnectionId) -> impl IntoView {
    let state = ui();
    let name = state
        .connections
        .with_untracked(|l| {
            l.iter()
                .find(|c| c.config.id == connection)
                .map(|c| c.config.name.clone())
        })
        .unwrap_or_default();
    let label = name.clone();
    let clear = move |_| {
        let (id, name) = (connection.clone(), name.clone());
        leptos::task::spawn_local(async move {
            match ipc::call::<_, u64>("purge_history", &serde_json::json!({ "id": id })).await {
                Ok(n) => {
                    state.notice.set(Some(match n {
                        1 => format!("Cleared the history of \"{name}\": 1 statement."),
                        n => format!(
                            "Cleared the history of \"{name}\": {} statements.",
                            crate::grid::thousands(n)
                        ),
                    }));
                    state.history_changed();
                }
                Err(e) => state.notice.set(Some(e.to_string())),
            }
            close();
        });
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="ch-title">
                <header id="ch-title">"Clear history"</header>
                <div class="body">
                    <p>{format!("Remove every statement recorded for \"{label}\"? This cannot be undone.")}</p>
                </div>
                <footer>
                    <button class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button class="btn danger" on:click=clear>"Clear history"</button>
                </footer>
            </div>
        </div>
    }
}

#[component]
fn CloseTabDialog(tab: String, unsaved_text: bool, pending: usize) -> impl IntoView {
    let state = ui();
    let title = state
        .tabs
        .with_untracked(|t| t.iter().find(|x| x.id == tab).map(|x| x.title.clone()))
        .unwrap_or_default();
    let id = tab.clone();
    let save_first = tab.clone();
    view! {
        <div class="backdrop">
            <div class="dialog" role="alertdialog" aria-modal="true" aria-labelledby="ct-title">
                <header id="ct-title">{format!("Close \"{title}\"?")}</header>
                <div class="body">
                    {unsaved_text.then(|| view! { <p>"Its text is not saved as a query, so closing the tab discards it."</p> })}
                    {(pending > 0).then(|| view! { <p>{if pending == 1 {
                        "Its result has 1 grid edit that is not saved, which is lost too.".to_owned()
                    } else {
                        format!("Its result has {pending} grid edits that are not saved, which are lost too.")
                    }}</p> })}
                </div>
                <footer>
                    <button class="btn" on:click=move |_| close()>"Keep it open"</button>
                    {unsaved_text.then(|| view! {
                        <button class="btn" on:click=move |_| {
                            crate::tabs::show(save_first.clone());
                            close();
                            crate::tabs::save_current();
                        }>"Save query"</button>
                    })}
                    <button class="btn danger close-tab" on:click=move |_| {
                        close();
                        crate::tabs::close(id.clone());
                    }>"Close tab"</button>
                </footer>
            </div>
        </div>
    }
}

/// Shows the window in `theme` ("light", "dark"), or as the system does for anything else.
pub fn apply_theme(theme: &str) {
    if let Some(root) = document().document_element() {
        let _ = match theme {
            "light" | "dark" => root.set_attribute("data-theme", theme),
            _ => root.remove_attribute("data-theme"),
        };
    }
}

/// Packs rows and lists tightly for "compact", or comfortably for anything else.
pub fn apply_density(density: &str) {
    let compact = density == "compact";
    if let Some(root) = document().document_element() {
        let _ = if compact {
            root.set_attribute("data-density", "compact")
        } else {
            root.remove_attribute("data-density")
        };
    }
    ui().compact.set(compact);
}

/// The row limit a plain SELECT gets unless "Limit" is unticked.
const DEFAULT_ROW_LIMIT: u64 = 1_000;

#[component]
fn SettingsDialog() -> impl IntoView {
    let state = ui();
    let theme = RwSignal::new("system".to_owned());
    let zoom = RwSignal::new(100u64);
    let density = RwSignal::new(if state.compact.get_untracked() {
        "compact".to_owned()
    } else {
        "comfortable".to_owned()
    });
    let row_limit = RwSignal::new(DEFAULT_ROW_LIMIT.to_string());
    let history = RwSignal::new(true);
    let update_check = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);
    // What "Check now" found: still asking, the newer version, this one is the latest, or why
    // GitHub could not be asked.
    let checked = RwSignal::new(None::<Result<Option<treasury_ipc::UpdateView>, String>>);
    let checking = RwSignal::new(false);
    let check_now = move |_| {
        checking.set(true);
        leptos::task::spawn_local(async move {
            let found = crate::app::check_for_update().await;
            if let Ok(update) = &found {
                state.update.set(update.clone());
            }
            checked.set(Some(found));
            checking.set(false);
        });
    };
    leptos::task::spawn_local(async move {
        if let Some(v) = crate::home::setting(treasury_ipc::Setting::Theme)
            .await
            .and_then(|v| v.as_str().map(str::to_owned))
        {
            theme.set(v);
        }
        if let Some(v) = crate::home::setting(treasury_ipc::Setting::RowLimit)
            .await
            .and_then(|v| v.as_u64())
        {
            row_limit.set(v.to_string());
        }
        if let Some(v) = crate::home::setting(treasury_ipc::Setting::Zoom)
            .await
            .and_then(|v| v.as_u64())
            .filter(|v| treasury_ipc::ZOOMS.contains(v))
        {
            zoom.set(v);
        }
        if let Some(v) = crate::home::setting(treasury_ipc::Setting::History)
            .await
            .and_then(|v| v.as_bool())
        {
            history.set(v);
        }
        if let Some(v) = crate::home::setting(treasury_ipc::Setting::UpdateCheck)
            .await
            .and_then(|v| v.as_bool())
        {
            update_check.set(v);
        }
    });
    let save = move |_| {
        let limit = match row_limit.get_untracked().trim().parse::<u64>() {
            Ok(n) if (1..=1_000_000).contains(&n) => n,
            _ => {
                error.set(Some(
                    "The row limit is a whole number from 1 to 1,000,000.".into(),
                ));
                return;
            }
        };
        let theme = theme.get_untracked();
        apply_theme(&theme);
        crate::home::set_setting(
            treasury_ipc::Setting::Theme,
            serde_json::Value::String(theme),
        );
        crate::home::set_setting(
            treasury_ipc::Setting::RowLimit,
            serde_json::Value::from(limit),
        );
        // The app applies a new size to the window as it keeps it.
        crate::home::set_setting(
            treasury_ipc::Setting::Zoom,
            serde_json::Value::from(zoom.get_untracked()),
        );
        let density = density.get_untracked();
        apply_density(&density);
        crate::home::set_setting(
            treasury_ipc::Setting::Density,
            serde_json::Value::String(density),
        );
        crate::home::set_setting(
            treasury_ipc::Setting::History,
            serde_json::Value::Bool(history.get_untracked()),
        );
        crate::home::set_setting(
            treasury_ipc::Setting::Hints,
            serde_json::Value::Bool(state.hints.get_untracked()),
        );
        crate::home::set_setting(
            treasury_ipc::Setting::UpdateCheck,
            serde_json::Value::Bool(update_check.get_untracked()),
        );
        close();
    };
    let walkthrough = move |_| {
        state.tutorial_done.set(false);
        crate::home::set_setting(
            treasury_ipc::Setting::TutorialDone,
            serde_json::Value::Bool(false),
        );
        state.active.set(None);
        close();
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="st-title">
                <header id="st-title">"Settings"</header>
                <div class="body">
                    <div class="field">
                        <label for="st-theme">"Theme"</label>
                        <select id="st-theme" on:change=move |ev| theme.set(event_target_value(&ev))>
                            {[("system", "Same as the system"), ("light", "Light"), ("dark", "Dark")]
                                .into_iter()
                                .map(|(v, l)| view! { <option value=v selected=move || theme.with(|t| t == v)>{l}</option> })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <label for="st-zoom">"Size"</label>
                        <select id="st-zoom" on:change=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<u64>() {
                                zoom.set(v);
                            }
                        }>
                            {treasury_ipc::ZOOMS
                                .into_iter()
                                .map(|p| view! { <option value=p.to_string() selected=move || zoom.get() == p>{format!("{p}%")}</option> })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <label for="st-density">"Rows"</label>
                        <select id="st-density" on:change=move |ev| density.set(event_target_value(&ev))>
                            {[("comfortable", "Comfortable"), ("compact", "Compact")]
                                .into_iter()
                                .map(|(v, l)| view! { <option value=v selected=move || density.with(|d| d == v)>{l}</option> })
                                .collect_view()}
                        </select>
                    </div>
                    <div class="field">
                        <label for="st-limit">"Row limit"</label>
                        <input id="st-limit" type="number" min="1" max="1000000"
                            prop:value=move || row_limit.get() on:input=move |ev| row_limit.set(event_target_value(&ev)) />
                    </div>
                    <div class="field">
                        <span></span>
                        <label><input type="checkbox" prop:checked=move || history.get()
                            on:change=move |ev| history.set(event_target_checked(&ev)) />" Keep a history of statements run"</label>
                    </div>
                    <div class="field">
                        <span></span>
                        <label><input type="checkbox" prop:checked=move || state.hints.get()
                            on:change=move |ev| state.hints.set(event_target_checked(&ev)) />" Show tips"</label>
                    </div>
                    <div class="field">
                        <span></span>
                        <label><input id="st-update" type="checkbox" prop:checked=move || update_check.get()
                            on:change=move |ev| update_check.set(event_target_checked(&ev)) />" Check for a new version at start and every 6 hours"</label>
                    </div>
                    <div class="field">
                        <span></span>
                        <span class="update-check">
                            <button class="btn small check-now" on:click=check_now disabled=move || checking.get()>
                                {move || if checking.get() { "Checking…" } else { "Check now" }}
                            </button>
                            {move || {
                                let version = state.facts.get().map(|f| f.version).unwrap_or_default();
                                checked.get().map(|found| match found {
                                    Ok(Some(u)) => {
                                        let v = u.version.clone();
                                        view! {
                                            <span class="found">{format!("Treasury {} is available.", u.version)}</span>
                                            <button class="btn small primary install" on:click=move |_| {
                                                crate::app::install_update(&v);
                                                close();
                                            }>"Install and restart"</button>
                                        }.into_any()
                                    }
                                    Ok(None) => view! {
                                        <span class="detail">{format!("Treasury {version} is the latest version.")}</span>
                                    }.into_any(),
                                    Err(e) => view! { <span class="failed">{format!("Could not check: {e}")}</span> }.into_any(),
                                })
                            }}
                        </span>
                    </div>
                    <div class="field">
                        <span></span>
                        <span><button class="btn small walkthrough" on:click=walkthrough>"Show the walkthrough again"</button></span>
                    </div>
                    <p class="detail">"History stays on this computer, encrypted, and production connections keep none. The version check asks GitHub which release is the latest; it carries nothing about your databases. An update installs only when you choose Install and restart."</p>
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <button class="btn about" on:click=move |_| state.dialog.set(Dialog::About)>"About Treasury"</button>
                    <button class="btn" on:click=move |_| close()>"Cancel"</button>
                    <button class="btn primary" on:click=save>"Save"</button>
                </footer>
            </div>
        </div>
    }
}

/// The version, the license, who wrote Treasury, and where its source, releases and issues are.
#[component]
fn AboutDialog() -> impl IntoView {
    let state = ui();
    let error = RwSignal::new(None::<String>);
    let open = move |link: treasury_ipc::Link| {
        error.set(None);
        leptos::task::spawn_local(async move {
            if let Err(e) =
                ipc::call::<_, ()>("open_link", &serde_json::json!({ "link": link })).await
            {
                error.set(Some(e.to_string()));
            }
        });
    };
    let link = move |link: treasury_ipc::Link, label: &'static str| {
        view! {
            <button class="btn small about-link" title=link.url() on:click=move |_| open(link)>{label}</button>
        }
    };
    view! {
        <div class="backdrop">
            <div class="dialog about" role="dialog" aria-modal="true" aria-labelledby="ab-title"
                on:keydown=move |ev| if ev.key() == "Escape" { close() }>
                <header id="ab-title">"About Treasury"</header>
                <div class="body">
                    <div class="about-head">
                        <img src="icon.svg" alt="" />
                        <div>
                            <div class="about-name">"Treasury "<span class="version">{move || {
                                state.facts.get().map(|f| f.version).unwrap_or_default()
                            }}</span></div>
                            <p class="detail">"An open-source database client for PostgreSQL, MySQL, MariaDB, SQL Server, MongoDB, Redis and Valkey."</p>
                        </div>
                    </div>
                    <dl class="about-rows">
                        <dt>"Author"</dt>
                        <dd><span>"Sepehr Mohseni"</span>{link(treasury_ipc::Link::Author, "sepehrmohseni.com")}</dd>
                        <dt>"License"</dt>
                        <dd><span>"MIT or Apache-2.0, at your choice. Free to use, change and share."</span></dd>
                        <dt>"Source"</dt>
                        <dd><span class="url">"github.com/sepehrmohseni/treasury"</span>{link(treasury_ipc::Link::Source, "Open")}</dd>
                        <dt>"Downloads"</dt>
                        <dd><span>"Installers for Linux, macOS and Windows."</span>{link(treasury_ipc::Link::Site, "Project page")}{link(treasury_ipc::Link::Releases, "Releases")}</dd>
                        <dt>"Problems"</dt>
                        <dd><span>"Report a problem or ask for a feature as a GitHub issue."</span>{link(treasury_ipc::Link::Issues, "Issues")}</dd>
                    </dl>
                    <p class="detail copyright">"Copyright (c) 2026 Sepehr Mohseni."</p>
                </div>
                {move || error.get().map(|e| view! { <div class="note danger dialog-alert" role="alert">{e}</div> })}
                <footer>
                    <button class="btn primary" on:click=move |_| close()>"Close"</button>
                </footer>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_save_says_what_it_changed() {
        assert_eq!(super::saved_text(1, false), "Saved. 1 row changed.");
        assert_eq!(
            super::saved_text(1_200, false),
            "Saved. 1,200 rows changed."
        );
        assert_eq!(
            super::saved_text(0, true),
            "Saved. The key's expiry changed."
        );
        assert_eq!(
            super::saved_text(2, true),
            "Saved. 2 rows and the key's expiry changed."
        );
    }
}
