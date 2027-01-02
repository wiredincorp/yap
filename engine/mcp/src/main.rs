//! `yap-mcp`: without arguments the server an MCP client starts; with one,
//! what the user does by hand.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use serde_json::json;
use yap_mcp::chain::from_state;
use yap_mcp::dialog::Window;
use yap_mcp::engine::Engine;
use yap_mcp::notify::{Desk, Https};
use yap_mcp::online::{Ended, Known, KnownFile, PUBLIC, Relay, only_one};
use yap_mcp::permission::{Policy, Rule, Tier};
use yap_mcp::plugins::{self, Plugins};
use yap_mcp::remote::{self, Grants, Relayed};
use yap_mcp::server::{MOST_FROM_WINDOW, Setup, TOOLS, YapServer, job_from_window, make_job, tier};
use yap_mcp::setup;
use yap_mcp::store::Store;
use yap_voice::advise::Goal;

const HELP: &str = "yap-mcp: lets an AI agent you chose see yap and, when you agree, change it.

An MCP client starts it without a command. By hand:
  yap-mcp setup [client]              what to paste where, for claude-code,
                                      claude-desktop, codex, cursor, vscode or other
  yap-mcp check                       whether it reaches yap, and what is allowed
  yap-mcp add-recording FILE.wav      gives it a copy of a recording, for a day
  yap-mcp send-analysis FILE.wav [GOAL] [--to chatgpt | claude | muse]
                                      measures a recording and leaves the numbers
                                      for an agent to find. With --to, that web
                                      app is told, if it subscribed
  yap-mcp copy-analysis FILE.wav      prints the numbers, to paste into any chat
  yap-mcp permissions [NAME RULE]     shows or sets them. NAME is a tool, or edit,
                                      sensitive, preview or read; RULE is allow,
                                      ask or deny
  yap-mcp web-code                    lets ChatGPT, Claude and Muse on the web in,
                                      and gives a code for connecting one. Add
                                      https://mcp.yap.rip/mcp there
  yap-mcp web-off                     keeps them out again, and signs all out
  yap-mcp serve ADDRESS [--port N] [--events]
                                      the same through a tunnel of your own, from
                                      ADDRESS to this PC. With --events
                                      they may ask to be told about analyses you
                                      send them; you agree in a window first
  yap-mcp web-apps [forget]           lists the connected ones, or signs all out
  yap-mcp pause | resume              stops every agent at once, and lets them again

Options, for trying it apart from your own yap:
  --pipe NAME  --data FOLDER  --plugins FILE  --relay ADDRESS";

struct Options {
    pipe: Option<String>,
    data: PathBuf,
    plugins: PathBuf,
    port: u16,
    events: bool,
    to: Option<&'static str>,
    relay: String,
    rest: Vec<String>,
}

fn options() -> Result<Options, String> {
    let folder =
        PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA is not set")?).join("MicChain");
    let mut out = Options {
        pipe: None,
        data: folder.join("mcp"),
        plugins: folder.join("plugin-scan.json"),
        port: remote::PORT,
        events: false,
        to: None,
        relay: PUBLIC.into(),
        rest: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--pipe" => out.pipe = Some(value()?),
            "--data" => out.data = value()?.into(),
            "--port" => out.port = value()?.parse().map_err(|_| "a port is a number")?,
            "--events" => out.events = true,
            "--to" => {
                out.to = match value()?.as_str() {
                    "chatgpt" => Some("ChatGPT"),
                    "claude" => Some("Claude"),
                    "muse" => Some("Muse"),
                    _ => return Err("--to is chatgpt, claude or muse".into()),
                }
            }
            "--relay" => out.relay = value()?,
            "--plugins" => out.plugins = value()?.into(),
            _ => out.rest.push(arg),
        }
    }
    Ok(out)
}

fn main() -> ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build();
    let result = match runtime {
        Ok(runtime) => {
            let result = runtime.block_on(run());
            // A read from standard input can't be cancelled; don't wait for it.
            runtime.shutdown_background();
            result
        }
        Err(error) => Err(error.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Standard output belongs to the protocol.
            eprintln!("yap-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}

fn save(store: &Store, policy: &Policy) -> Result<(), String> {
    let text = serde_json::to_string_pretty(policy).map_err(|e| e.to_string())?;
    std::fs::write(store.policy_file(), text).map_err(|e| e.to_string())
}

fn goal(text: Option<&str>) -> Result<Option<Goal>, String> {
    let Some(text) = text else { return Ok(None) };
    serde_json::from_value(json!(text)).map(Some).map_err(|_| {
        let all: Vec<_> = Goal::ALL
            .iter()
            .filter_map(|g| json!(g).as_str().map(str::to_owned))
            .collect();
        format!("there is no goal {text:?}; there are {}", all.join(", "))
    })
}

async fn run() -> Result<(), String> {
    let options = options()?;
    let words: Vec<&str> = options.rest.iter().map(String::as_str).collect();
    if let ["--plugin-worker", folder] = words[..] {
        return plugins::work(Path::new(folder)).await;
    }
    if options.events && !matches!(words[..], ["serve", _]) {
        return Err("--events goes with serve".into());
    }
    if options.to.is_some() && !matches!(words[..], ["send-analysis", ..]) {
        return Err("--to goes with send-analysis".into());
    }
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    if let ["setup", ref client @ ..] = words[..] {
        let clients = if client.is_empty() {
            setup::CLIENTS.to_vec()
        } else {
            client.to_vec()
        };
        for client in clients {
            let (place, text) = setup::snippet(client, &program).ok_or_else(|| {
                format!(
                    "there is no client {client:?}; there are {}",
                    setup::CLIENTS.join(", ")
                )
            })?;
            println!("{client}\n{place}:\n\n{text}\n");
        }
        return Ok(());
    }
    if matches!(words[..], ["help" | "--help" | "-h"]) {
        println!("{HELP}");
        return Ok(());
    }
    let pipe = options.pipe;
    let engine = pipe.clone().map_or_else(Engine::of_this_user, Engine::new);
    let store = Store::open(options.data).map_err(|e| format!("its folder can't be used: {e}"))?;
    let plugins = Plugins {
        list: options.plugins,
        worker: program.clone(),
    };
    match words[..] {
        [] => {
            let server = YapServer::new(Setup {
                engine,
                plugins,
                store,
                ask: Arc::new(Window),
            });
            let running = server
                .serve(rmcp::transport::stdio())
                .await
                .map_err(|e| e.to_string())?;
            running.waiting().await.map_err(|e| e.to_string())?;
        }
        ["serve", address] => {
            let public = remote::public_address(address)?;
            let ask = Arc::new(Window);
            let grants = Grants::new(store.root());
            let desk = if options.events {
                let post = Https::new(tokio::runtime::Handle::current())?;
                Some(Arc::new(Desk::new(
                    Box::new(post),
                    ask.clone(),
                    store.clone(),
                    grants.clone(),
                    Duration::from_secs(2),
                )))
            } else {
                None
            };
            let server = YapServer::new(Setup {
                engine,
                plugins,
                store,
                ask: ask.clone(),
            });
            // This PC only. Never the network.
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", options.port))
                .await
                .map_err(|e| format!("port {} can't be used: {e}", options.port))?;
            println!("{public}/mcp, answered on 127.0.0.1:{}", options.port);
            if let Some(desk) = desk.clone() {
                println!("Web apps may ask to be told about analyses you send them.");
                std::thread::spawn(move || {
                    loop {
                        desk.deliver();
                        std::thread::sleep(Duration::from_secs(2));
                    }
                });
            }
            let router = remote::router(public, server, ask, grants, desk);
            axum::serve(listener, router)
                .await
                .map_err(|e| e.to_string())?;
        }
        // Started by web-code and by yap, and ends with yap.
        ["online"] => {
            let folder = store.root().to_owned();
            let file = KnownFile::new(&folder);
            let known = file
                .read()?
                .ok_or("web apps are off; yap-mcp web-code lets them in")?;
            let Some(_only) = only_one(&folder) else {
                return Ok(());
            };
            let relay = Relay::new(&options.relay)?;
            let ask = Arc::new(Window);
            let server = YapServer::new(Setup {
                engine: engine.clone(),
                plugins,
                store,
                ask: ask.clone(),
            });
            let grants = Grants::new(&folder);
            let pc = Relayed::new(PUBLIC.into(), known.pc.clone(), server, ask, grants.clone());
            tokio::select! {
                ended = relay.stay(&known, Arc::new(pc)) => match ended {
                    Ended::Replaced => {}
                    Ended::Unknown => {
                        // The tokens carry the old ID, so they are of no use.
                        file.forget()?;
                        grants.forget()?;
                        return Err("the relay doesn't know this PC any more; connect your web apps again".into());
                    }
                },
                () = while_wanted(&file, &known, &engine) => {}
            }
        }
        ["web-code"] => {
            let folder = store.root().to_owned();
            let (file, relay) = (KnownFile::new(&folder), Relay::new(&options.relay)?);
            let known = match file.read()? {
                Some(known) => known,
                None => {
                    let known = relay.join().await?;
                    file.save(&known)?;
                    known
                }
            };
            if only_one(&folder).is_some() {
                go_online(&program, &folder, &options.relay, pipe.as_deref())?;
            }
            // It takes a moment to connect.
            for _ in 0..15 {
                if let Some(code) = relay.code(&known).await? {
                    println!("{code}");
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            return Err("this PC can't connect to yap's web address".into());
        }
        ["web-off"] => {
            KnownFile::new(store.root()).forget()?;
            Grants::new(store.root()).forget()?;
            println!("Web apps are signed out and can't reach this PC.");
        }
        ["web-apps"] => {
            let all = Grants::new(store.root()).all()?;
            if all.is_empty() {
                println!("No web app is connected.");
            }
            for grant in all {
                println!("{} since {}", grant.app, yap_mcp::iso(grant.since));
            }
        }
        ["web-apps", "forget"] => {
            Grants::new(store.root()).forget()?;
            println!("Every web app is signed out.");
        }
        ["check"] => {
            match engine.connect().await {
                Ok(session) => println!(
                    "yap {} answers.",
                    session.hello["version"].as_str().unwrap_or("?")
                ),
                Err(error) => println!("{error}"),
            }
            println!("{} plugins are known.", plugins.installed()?.len());
            show(&Policy::load(&store.policy_file())?);
        }
        ["add-recording", file] => {
            let recording = store.add_recording(Path::new(file))?;
            println!("{} is {} for a day.", recording.name, recording.id);
        }
        ["send-analysis", file, ref aim @ ..] if aim.len() < 2 => {
            let aim = goal(aim.first().copied())?;
            let recording = store.add_recording(Path::new(file))?;
            // Fine without yap running.
            let chain = engine.state().await.ok().and_then(|s| from_state(&s).ok());
            let job = make_job(
                &store,
                &plugins,
                &recording.id,
                aim,
                chain.as_ref(),
                options.to,
            )?;
            let id = job["id"].as_str().unwrap_or("?");
            match options.to {
                None => println!(
                    "{id} is ready for an agent to read with get_job. Nothing left this PC."
                ),
                Some(app) => println!(
                    "{id} is ready for {app}. It is told now if \"yap-mcp serve --events\" runs and it subscribed; if not, it can read it with get_job."
                ),
            }
        }
        // For yap's window, not for people: the numbers come on standard
        // input, and the ID goes back.
        ["take-analysis"] => {
            let mut text = Vec::new();
            std::io::stdin()
                .take(MOST_FROM_WINDOW as u64 + 1)
                .read_to_end(&mut text)
                .map_err(|e| e.to_string())?;
            let chain = engine.state().await.ok().and_then(|s| from_state(&s).ok());
            let job = job_from_window(&store, &plugins, &text, chain.as_ref())?;
            println!("{}", job["id"].as_str().unwrap_or_default());
        }
        ["copy-analysis", file] => {
            let recording = store.add_recording(Path::new(file))?;
            let analysis = yap_voice::measure::analyze(&store.clip(&recording.id)?);
            store.forget_recording(&recording.id)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&analysis).map_err(|e| e.to_string())?
            );
        }
        ["permissions"] => show(&Policy::load(&store.policy_file())?),
        ["permissions", name, rule] => {
            let mut policy = Policy::load(&store.policy_file())?;
            let rule: Rule =
                serde_json::from_value(json!(rule)).map_err(|_| "a rule is allow, ask or deny")?;
            match serde_json::from_value::<Tier>(json!(name)) {
                Ok(Tier::Read) => policy.read = rule,
                Ok(Tier::Preview) => policy.preview = rule,
                Ok(Tier::Edit) => policy.edit = rule,
                Ok(Tier::Sensitive) => policy.sensitive = rule,
                Err(_) if TOOLS.iter().any(|t| t.0 == name) => {
                    policy.tools.insert(name.into(), rule);
                }
                Err(_) => return Err(format!("there is no tool {name:?}")),
            }
            save(&store, &policy)?;
            if rule == Rule::Allow && tier(name) == Tier::Sensitive {
                println!(
                    "You are still asked each time: this can be heard by others, reaches a device or can't be undone."
                );
            }
            show(&policy);
        }
        ["pause" | "resume"] => {
            let mut policy = Policy::load(&store.policy_file())?;
            policy.paused = words[0] == "pause";
            save(&store, &policy)?;
            println!(
                "{}",
                if policy.paused {
                    "Every agent is stopped."
                } else {
                    "Agents may ask again."
                }
            );
        }
        _ => return Err(format!("this isn't something it can do\n\n{HELP}")),
    }
    Ok(())
}

/// Until the user turns it off, or yap has been closed for a minute.
async fn while_wanted(file: &KnownFile, known: &Known, engine: &Engine) {
    let mut seen = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        // One that can't be read right now says nothing.
        if file.read().is_ok_and(|now| now.as_ref() != Some(known)) {
            return;
        }
        if engine.is_there() {
            seen = Instant::now();
        } else if seen.elapsed() > Duration::from_secs(60) {
            return;
        }
    }
}

/// Starts this program once more, on its own.
fn go_online(program: &Path, folder: &Path, relay: &str, pipe: Option<&str>) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.arg("online").arg("--data").arg(folder);
    command.args(["--relay", relay]);
    if let Some(pipe) = pipe {
        command.args(["--pipe", pipe]);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

fn show(policy: &Policy) {
    if policy.paused {
        println!("Paused: no agent can do anything. yap-mcp resume lets them again.");
    }
    for rule in [Rule::Allow, Rule::Ask, Rule::Deny] {
        let tools: Vec<_> = TOOLS
            .iter()
            .filter(|(t, k)| policy.rule(t, *k) == rule)
            .map(|t| t.0)
            .collect();
        if !tools.is_empty() {
            let name = match rule {
                Rule::Allow => "Allowed",
                Rule::Ask => "You are asked",
                Rule::Deny => "Off",
            };
            println!("{name}: {}", tools.join(", "));
        }
    }
}
