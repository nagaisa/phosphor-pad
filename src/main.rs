//! Phosphor: a retro-terminal macro deck you open in any browser.
#![recursion_limit = "256"]

mod alerts;
mod autostart;
mod console;
mod debuglog;
mod engine;
mod farewell;
mod iconpacks;
mod layouts;
mod profiles;
mod packs;
mod plugin;
mod process;
mod server;
mod sounds;
mod tls;
mod store;
mod topics;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use serde_json::json;

use engine::Engine;
use plugin::PluginManager;
use store::Store;

pub struct App {
    pub store: Arc<Store>,
    pub engine: Engine,
    pub plugins: PluginManager,
    pub packs: packs::Packs,
    pub http: reqwest::Client,
    pub auth: server::Auth,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub port: u16,
    pub host: String,
    /// The secure address, if it's on (Settings → Connect).
    pub tls: parking_lot::Mutex<tls::Status>,
    /// Different every time Phosphor starts (or restarts): decks that see a new one reload.
    pub run_id: String,
}

impl App {
    /// The deck was edited: restart live keys that changed and tell every deck.
    pub fn deck_changed(self: &Arc<Self>, origin: Option<&str>) {
        self.engine.sync_mounts(self);
        self.tell_plugins();
        self.engine.broadcast(&json!({"t": "deck", "deck": self.store.deck(), "from": origin}));
    }
    /// Plugins were turned on/off, installed, or changed settings.
    pub fn plugins_changed(self: &Arc<Self>) {
        self.engine.sync_mounts(self);
        self.engine.broadcast(&json!({"t": "plugins", "plugins": self.plugins.listing(self), "actions": self.plugins.catalog(self)}));
    }
    /// Theme packs were added, removed, or turned on or off.
    pub fn packs_changed(self: &Arc<Self>) {
        self.engine.broadcast(&json!({"t": "themepacks", "themepacks": self.packs.listing(self)}));
        let looks = alerts::sizes(self);
        for p in self.plugins.all_running() {
            p.send(&json!({"type": "alert-looks", "looks": looks}));
        }
        self.plugins_changed(); // the looks an alert can have are in its fields
    }
    /// The deck as plugins see it: the keys that are theirs, its colour, the look on it.
    fn tell_plugins(self: &Arc<Self>) {
        let deck = self.store.deck();
        for p in self.plugins.all_running() {
            p.tell_keys(&deck);
        }
        self.plugins.topics.publish(self, "phosphor/look", deck["activeLook"].clone());
        self.engine.news.notify_one();
    }
}

#[derive(Parser)]
#[command(name = "phosphor", version, about = "Retro-terminal macro deck in your browser")]
struct Args {
    /// Port to listen on
    #[arg(long, default_value_t = 7430)]
    port: u16,
    /// Show the PIN and stop, without starting anything. For the copy that starts when you log in, or --data
    #[arg(long)]
    pin: bool,
    /// Address to listen on
    #[arg(long, default_value = "0.0.0.0")]
    host: String,
    /// Folder for settings, plugins and images (default ./data)
    #[arg(long)]
    data: Option<PathBuf>,
    /// Folder with the web app (default: ./web next to the program or source)
    #[arg(long)]
    web: Option<PathBuf>,
    /// Folder with the plugins that come with Phosphor (default: ./plugins next to the program or source)
    #[arg(long)]
    plugins: Option<PathBuf>,
    /// Folder with the theme packs that come with Phosphor (default: ./themepacks next to the program or source)
    #[arg(long)]
    themepacks: Option<PathBuf>,
    /// Verbose logging
    #[arg(long)]
    debug: bool,
}

/// A folder that comes with Phosphor: where the command line says, or by `name` where it was started,
/// near the program, or with the source. `has` tells the right one.
fn find(arg: Option<PathBuf>, name: &str, has: impl Fn(&Path) -> bool) -> PathBuf {
    if let Some(p) = arg {
        return p;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let near = exe.ancestors().skip(1).take(4).map(|a| a.join(name));
    std::iter::once(PathBuf::from(name)).chain(near).chain([Path::new(env!("CARGO_MANIFEST_DIR")).join(name)])
        .find(|p| has(p)).unwrap_or_else(|| name.into())
}

/// `--pin`: the PIN, read from the settings file. As a service there's no terminal that shows it.
fn show_pin(args: &Args) -> anyhow::Result<()> {
    use anyhow::Context;
    let service = if args.data.is_none() { autostart::service_options() } else { None };
    let data = args.data.clone().or_else(|| service.as_ref().map(|(d, _)| d.clone())).unwrap_or_else(|| "data".into());
    let file = data.join("config.json");
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("can't read {} (say where Phosphor keeps its settings with --data)", file.display()))?;
    let config: serde_json::Value = serde_json::from_str(&text).with_context(|| format!("can't understand {}", file.display()))?;
    match config["auth"]["pin"].as_str().filter(|p| !p.is_empty()) {
        Some(pin) => println!("PIN   {pin}"),
        None => println!("PIN   none set: any device on your network can use the deck"),
    }
    println!("Deck  http://localhost:{}", service.and_then(|(_, p)| p).unwrap_or(args.port));
    println!("Data  {}", data.display());
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if args.pin {
        return show_pin(&args);
    }
    console::init();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let result = rt.block_on(run(args));
    drop(rt); // stops programs still running (kill_on_drop), also before starting again
    if let Err(e) = result {
        console::restore();
        return Err(e);
    }
    console::end()
}

async fn run(args: Args) -> anyhow::Result<()> {
    debuglog::init(args.debug);
    // one TLS library for everything (the secure address, Twitch events): pick it before anything asks
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let data_dir = args.data.clone().unwrap_or_else(|| "data".into());
    let store = Store::load(&data_dir)?;
    let web_dir = find(args.web, "web", |p| p.join("index.html").is_file());
    let http = reqwest::Client::builder()
        .user_agent(concat!("Phosphor/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let app = Arc::new(App {
        store: store.clone(),
        engine: Engine::default(),
        plugins: PluginManager::new(find(args.plugins, "plugins", |p| !plugin::bundled(p, "plugin.toml").is_empty()), data_dir.clone()),
        packs: packs::Packs::new(find(args.themepacks, "themepacks", |p| !plugin::bundled(p, "pack.toml").is_empty()), &data_dir),
        http,
        auth: server::Auth::default(),
        data_dir,
        web_dir,
        port: args.port,
        host: args.host.clone(),
        tls: Default::default(),
        run_id: format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)),
    });
    app.engine.load_toggles(&app.data_dir);
    app.tell_plugins();
    alerts::share(&app);
    sounds::share(&app);
    app.plugins.load_all(&app).await;
    app.engine.sync_mounts(&app);
    // tell plugins when decks come and go, or start wanting something
    let app4 = app.clone();
    tokio::spawn(async move {
        loop {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), app4.engine.news.notified()).await;
            let status = app4.engine.status(&app4);
            for p in app4.plugins.all_running() {
                p.tell_status(&status);
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await; // changes come in bursts
        }
    });
    // pause live keys that have been off every screen for a while (and catch any missed restarts)
    let app3 = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            app3.engine.sync_mounts(&app3);
        }
    });

    let addr: SocketAddr = format!("{}:{}", args.host, args.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| anyhow::anyhow!("can't listen on {addr}: {e}"))?;
    // Send small messages (key feedback, visualizer frames) at once instead of letting the network
    // stack hold them back to batch them (Nagle's algorithm adds up to ~40 ms per message).
    use axum::serve::ListenerExt;
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    });
    let secure = start_https(&app, &args.host).await;
    banner(&app, console::watch());
    farewell::watch(&app);

    let router = server::router(app.clone());
    // Ctrl+C, or SIGTERM (kill, systemd): stop cleanly so plugins can tidy up (e.g. the soundboard's virtual mic)
    let app2 = app.clone();
    let (stopping, mut stop) = tokio::sync::watch::channel(false);
    let shutdown = async move {
        #[cfg(unix)]
        {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
            let mut hup = (!farewell::hangup_ignored()).then(|| tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).expect("signal handler"));
            let why = tokio::select! {
                _ = tokio::signal::ctrl_c() => "closed",
                _ = term.recv() => "stopped",
                _ = console::restart_asked() => "restart",
                _ = async { match &mut hup { Some(h) => h.recv().await, None => std::future::pending().await } } => "terminal",
            };
            farewell::goodbye(&app2, why).await;
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
            farewell::goodbye(&app2, "closed").await;
        }
        stopping.send_replace(true);
        insist(app2);
    };
    if let Some(l) = secure {
        let (router, mut stop) = (router.clone(), stop.clone());
        tokio::spawn(async move {
            let l = l.tap_io(|_| {}); // (axum knows a tapped listener's address type)
            let s = axum::serve(l, router.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move { let _ = stop.wait_for(|s| *s).await; });
            if let Err(e) = s.await {
                tracing::error!("secure address stopped: {e}");
            }
        });
    }
    let serve = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(shutdown);
    // Let requests finish, but not for long: the YouTube Music script always has one waiting, and browsers
    // keep spare connections open that never end.
    tokio::select! {
        r = async { serve.await } => r?,
        _ = async {
            let _ = stop.wait_for(|s| *s).await;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        } => {}
    }
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "\n  {}…", if console::restarting() { "restarting" } else { "shutting down" }); // the terminal may be gone: that mustn't stop the tidying up
    console::set_pause(phosphor_sdk::num(&app.store.deck()["theme"]["restartPause"]).unwrap_or(10.0));
    app.engine.shutdown();
    app.plugins.shutdown(&app).await;
    app.store.save_now();
    Ok(())
}

/// The secure address (Settings → Connect), when it's turned on. Problems are shown there, not fatal.
async fn start_https(app: &Arc<App>, host: &str) -> Option<tls::TlsListener> {
    let (on, port) = app.store.https();
    if !on {
        return None;
    }
    let fail = |e: String| {
        tracing::error!("secure address: {e}");
        *app.tls.lock() = tls::Status { error: Some(e), ..Default::default() };
        None
    };
    if port == app.port {
        return fail(format!("port {port} is already the normal address"));
    }
    let data = app.data_dir.clone();
    let names = tls::names(&server::lan_addresses());
    let t = match tokio::task::spawn_blocking(move || tls::load(&data, &names)).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => return fail(format!("{e:#}")),
        Err(e) => return fail(e.to_string()),
    };
    let addr: SocketAddr = match format!("{host}:{port}").parse() {
        Ok(a) => a,
        Err(e) => return fail(e.to_string()),
    };
    let tcp = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => return fail(format!("can't listen on port {port}: {e}")),
    };
    match tls::TlsListener::new(tcp, t.config) {
        Ok(l) => {
            *app.tls.lock() = tls::Status { port: Some(port), error: None, fingerprint: Some(t.ca_fingerprint) };
            Some(l)
        }
        Err(e) => fail(e.to_string()),
    }
}

/// Once stopping: a second Ctrl+C quits on the spot, and so does tidying up that takes too long.
fn insist(app: Arc<App>) {
    let a = app.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            a.store.save_now();
            console::restore();
            std::process::exit(130);
        }
    });
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(8));
        if console::stopped() { return; } // only resting before a restart
        app.store.save_now();
        console::finish(0);
    });
}

fn banner(app: &App, keys: bool) {
    let g = "\x1b[38;2;51;255;102m";
    let d = "\x1b[2m";
    let r = "\x1b[0m";
    let auth = app.store.auth();
    println!();
    println!("{g}  ██████╗ ██╗  ██╗ ██████╗ ███████╗██████╗ ██╗  ██╗ ██████╗ ██████╗{r}");
    println!("{g}  ██╔══██╗██║  ██║██╔═══██╗██╔════╝██╔══██╗██║  ██║██╔═══██╗██╔══██╗{r}");
    println!("{g}  ██████╔╝███████║██║   ██║███████╗██████╔╝███████║██║   ██║██████╔╝{r}");
    println!("{g}  ██╔═══╝ ██╔══██║██║   ██║╚════██║██╔═══╝ ██╔══██║██║   ██║██╔══██╗{r}");
    println!("{g}  ██║     ██║  ██║╚██████╔╝███████║██║     ██║  ██║╚██████╔╝██║  ██║{r}");
    println!("{g}  ╚═╝     ╚═╝  ╚═╝ ╚═════╝ ╚══════╝╚═╝     ╚═╝  ╚═╝ ╚═════╝ ╚═╝  ╚═╝{r}  {d}v{}{r}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("  {d}this computer{r}   {g}http://localhost:{}{r}", app.port);
    for a in server::lan_addresses() {
        println!("  {d}other devices{r}   {g}http://{a}:{}{r}", app.port);
    }
    let st = app.tls.lock().clone();
    if let Some(p) = st.port {
        for a in server::lan_addresses() {
            println!("  {d}secure{r}          {g}https://{a}:{p}{r}");
        }
    } else if let Some(e) = st.error {
        println!("  {d}secure{r}          \x1b[31m{e}{r}");
    }
    if let Some(pin) = auth["pin"].as_str().filter(|p| !p.is_empty()) {
        println!("  {d}pin{r}             {g}{pin}{r}");
    }
    println!("  {d}data{r}            {}", app.data_dir.display());
    if keys {
        println!("  {d}keys{r}            {g}Ctrl+R{r} {d}restart{r}   {g}Ctrl+C{r} {d}stop{r}");
    }
    println!();
}
