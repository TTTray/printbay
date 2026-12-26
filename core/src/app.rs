// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::{camera::Cam, config::*, db::Db, driver::Driver, model::*, worker::Worker};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, atomic::{AtomicBool, AtomicI64, Ordering}},
    time::Duration,
};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio_util::sync::CancellationToken;

/// Things that happened, handled by the tracker (history, alerts, timelapse, queue).
#[derive(Debug, Clone)]
pub enum Event {
    Status { printer: String, from: Status, to: Status },
    Layer { printer: String },
    Problem { printer: String, text: String },
    HistoryChanged { printer: String },
}

#[derive(Clone, Serialize)]
pub struct ConsoleLine {
    pub t: i64,
    pub k: &'static str, // in | out | err
    pub s: String,
}

pub const TEMP_STEP: u64 = 5;
const TEMP_KEEP: usize = 720; // one hour

#[derive(Default)]
pub struct TempHist {
    pub start: i64,
    pub series: BTreeMap<String, VecDeque<(f32, f32)>>,
}

pub struct Printer {
    pub id: String,
    pub cfg: RwLock<PrinterCfg>,
    pub state: Mutex<PrinterState>,
    pub temps: Mutex<TempHist>,
    pub console: Mutex<VecDeque<ConsoleLine>>,
    pub driver: Arc<dyn Driver>,
    pub cam: Arc<Cam>,
    pub cancel: CancellationToken,
    pub hot_since: Mutex<Option<i64>>,
    pub hot_alerted: AtomicBool,
    pub off_soon: AtomicBool,
    pub was_on: AtomicBool,
    pub grabbing: AtomicBool,
    /// A file is on its way, so nothing else may be sent.
    pub sending: AtomicBool,
    /// When it dropped off, in the last hour.
    pub drops: Mutex<VecDeque<i64>>,
    /// 0 while not printing.
    pub printing_since: AtomicI64,
    pub checked_ok: AtomicI64,
    app: std::sync::Weak<App>,
}

impl Printer {
    pub fn new(app: &Arc<App>, cfg: PrinterCfg, driver: Arc<dyn Driver>) -> Arc<Self> {
        let cam = Cam::new(app, &cfg);
        let bed_clear = app.db.get::<bool>(&format!("bed_clear:{}", cfg.id)).unwrap_or(false);
        Arc::new(Self {
            id: cfg.id.clone(),
            state: Mutex::new(PrinterState {
                caps: driver.caps(), bed_clear, speed: 1.0, flow: 1.0,
                camera: !cfg.camera_url.is_empty(), ..Default::default()
            }),
            cfg: RwLock::new(cfg),
            temps: Default::default(),
            console: Default::default(),
            driver, cam,
            cancel: CancellationToken::new(),
            hot_since: Mutex::new(None),
            hot_alerted: AtomicBool::new(false),
            off_soon: AtomicBool::new(false),
            was_on: AtomicBool::new(false),
            grabbing: AtomicBool::new(false),
            sending: AtomicBool::new(false),
            drops: Default::default(),
            printing_since: Default::default(),
            checked_ok: Default::default(),
            app: Arc::downgrade(app),
        })
    }
    pub fn app(&self) -> Option<Arc<App>> { self.app.upgrade() }
    pub fn name(&self) -> String { self.cfg.read().name.clone() }

    /// Change state, then tell the page and the tracker what moved.
    pub fn update(&self, f: impl FnOnce(&mut PrinterState)) {
        let Some(app) = self.app() else { return };
        let (mut ev, mut back, mut taken) = (vec![], false, false);
        {
            let mut s = self.state.lock();
            let (st, layer, probs) = (s.status, s.job.layer, s.problems.clone());
            f(&mut s);
            if s.status != Status::Offline {
                let first = !self.was_on.swap(true, Ordering::Relaxed);
                back = s.offline_since.is_some() || first;
                // Back with another finished print than the one that was cleared away: there is something on the bed.
                if st == Status::Offline && s.bed_clear && !s.job.file.is_empty() && app.db.get::<String>(&format!("bed_job:{}", self.id)).unwrap_or_default() != bed_job(&s.job) {
                    s.bed_clear = false;
                    taken = true;
                }
                (s.offline_since, s.last_shot, s.cut_print) = (None, None, false);
            }
            if s.status != st {
                self.printing_since.store(if s.status == Status::Printing { now() } else { 0 }, Ordering::Relaxed);
                if s.status == Status::Offline { let mut d = self.drops.lock(); if d.len() > 200 { d.pop_front(); } d.push_back(now()); }
                if s.status.active() && !st.active() {
                    s.bed_clear = false;
                    taken = true;
                }
                ev.push(Event::Status { printer: self.id.clone(), from: st, to: s.status });
            }
            if s.status == Status::Printing && s.job.layer != layer {
                if s.job.layer.is_some() {
                    ev.push(Event::Layer { printer: self.id.clone() });
                }
            }
            for p in &s.problems {
                if !probs.iter().any(|o| o.code == p.code) {
                    ev.push(Event::Problem { printer: self.id.clone(), text: p.text.clone() });
                }
            }
        }
        // Saved too, or a restart would bring the old mark back.
        if taken { let _ = app.db.set(&format!("bed_clear:{}", self.id), &false); }
        if back { let _ = app.db.set(&format!("off:{}", self.id), &None::<i64>); }
        for e in ev {
            let _ = app.events.send(e);
        }
        app.dirty.notify_one();
    }
    pub fn offline(&self, why: &str) {
        // System error text helps nobody on a phone; the log has it.
        let why = if why.contains("(os error") { "Nothing answered at the printer's address. Is it switched on?" } else { why };
        let why = &match (why.find("Mqtt state: "), why.find(" Bambu account:")) {
            (Some(a), Some(b)) if a < b => format!("{}The printer closed the connection.{}", &why[..a], &why[b..]),
            (Some(a), None) => format!("{}The printer closed the connection.", &why[..a]),
            _ => why.to_owned(),
        };
        let Some(app) = self.app() else { return };
        let k = format!("off:{}", self.id);
        // A restart of Print Bay must not reset the clock on a printer that was already gone.
        let since = self.state.lock().offline_since.or_else(|| if self.was_on.load(Ordering::Relaxed) { None } else { app.db.get(&k) });
        let since = since.unwrap_or_else(|| { let t = now(); let _ = app.db.set(&k, &t); t });
        let shot = self.cam.newest_at();
        self.update(|s| {
            if s.status != Status::Offline { s.cut_print = s.status.active() }
            s.status = Status::Offline;
            s.message = why.to_owned();
            s.offline_since = Some(since);
            s.last_shot = shot;
        });
    }
    pub fn log(&self, k: &'static str, line: &str) {
        let l = ConsoleLine { t: now(), k, s: line.chars().take(2000).collect() };
        {
            let mut c = self.console.lock();
            if c.len() >= 300 {
                c.pop_front();
            }
            c.push_back(l.clone());
        }
        if let Some(app) = self.app() {
            app.push(json!({"t":"console","id":self.id,"line":l}));
        }
    }
    pub fn sample_temps(&self) {
        let s = self.state.lock();
        let mut h = self.temps.lock();
        if s.status == Status::Offline {
            h.series.clear();
            return;
        }
        let n = h.series.values().map(|v| v.len()).max().unwrap_or(0);
        if n == 0 {
            h.start = now();
        }
        for x in &s.heaters {
            let e = h.series.entry(x.id.clone()).or_insert_with(|| VecDeque::from(vec![(0.0, 0.0); n]));
            e.push_back((r1(x.temp) as f32, x.target as f32));
        }
        if n >= TEMP_KEEP {
            for v in h.series.values_mut() {
                v.pop_front();
            }
            h.start += TEMP_STEP as i64;
        }
    }
}

/// Tells one finished print from another.
fn bed_job(j: &Job) -> String { format!("{}|{:.0}", j.file, j.elapsed) }

pub struct App {
    pub env: Env,
    pub db: Db,
    pub http: reqwest::Client,
    pub worker: Worker,
    pub printers: RwLock<Vec<Arc<Printer>>>,
    pub events: mpsc::UnboundedSender<Event>,
    pub dirty: Notify,
    pub push: broadcast::Sender<Arc<str>>,
    last: Mutex<HashMap<String, Value>>,
    pub auth: crate::auth::Auth,
    pub queue_wake: Notify,
    pub slices: Mutex<Vec<crate::slice::Job>>,
    /// Printer -> file and what each loaded place will use.
    pub jobs: Mutex<HashMap<String, (String, Vec<(String, f64)>)>>,
    /// Bot -> what is wrong, empty when it is listening.
    pub bots: Mutex<HashMap<String, String>>,
    pub alerts_changed: Notify,
    pub health: Mutex<crate::health::State>,
}

impl App {
    pub fn new(env: Env) -> anyhow::Result<(Arc<Self>, mpsc::UnboundedReceiver<Event>)> {
        for d in ["files", "timelapse", "tmp", "snaps", "backups", "last"] {
            std::fs::create_dir_all(env.data.join(d))?;
        }
        let db = Db::open(&env.data.join("printbay.db"))?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .pool_max_idle_per_host(2)
            .redirect(reqwest::redirect::Policy::limited(3))
            .build()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let auth = crate::auth::Auth::new(&env)?;
        let worker = Worker::new(&env);
        Ok((
            Arc::new(Self {
                env, db, http, worker, auth,
                printers: Default::default(),
                events: tx,
                dirty: Notify::new(),
                push: broadcast::channel(256).0,
                last: Default::default(),
                queue_wake: Notify::new(),
                slices: Default::default(),
                jobs: Default::default(),
                bots: Default::default(),
                alerts_changed: Notify::new(),
                health: Default::default(),
            }),
            rx,
        ))
    }
    pub fn printer(&self, id: &str) -> Option<Arc<Printer>> {
        self.printers.read().iter().find(|p| p.id == id).cloned()
    }
    pub fn list(&self) -> Vec<Arc<Printer>> { self.printers.read().clone() }

    pub fn push(&self, v: Value) {
        if self.push.receiver_count() > 0 {
            let _ = self.push.send(v.to_string().into());
        }
    }
    /// Tell open pages to reload a list.
    pub fn changed(&self, what: &str) { self.push(json!({"t":"changed","what":what})); }

    fn snapshot(&self) -> HashMap<String, Value> {
        self.list()
            .iter()
            .map(|p| (p.id.clone(), serde_json::to_value(&*p.state.lock()).unwrap_or_default()))
            .collect()
    }
    /// New page: subscribe and take the exact state later patches build on.
    pub fn join(&self) -> (broadcast::Receiver<Arc<str>>, Value) {
        let mut last = self.last.lock();
        if self.push.receiver_count() == 0 {
            *last = self.snapshot();
        }
        let rx = self.push.subscribe();
        let printers: Vec<Value> = self
            .list()
            .iter()
            .map(|p| {
                let c = p.cfg.read();
                json!({"id":p.id,"name":c.name,"model":c.model,"kind":c.kind,"rotate":c.rotate,
                    "s":last.get(&p.id).cloned().unwrap_or(Value::Null)})
            })
            .collect();
        (rx, json!({"t":"all","printers":printers}))
    }
    pub fn resync(&self) {
        let mut last = self.last.lock();
        *last = self.snapshot();
        drop(last);
        self.push(json!({"t":"resync"}));
    }
    pub async fn publisher(self: Arc<Self>) {
        loop {
            self.dirty.notified().await;
            if self.push.receiver_count() > 0 {
                let mut last = self.last.lock();
                for p in self.list() {
                    let new = serde_json::to_value(&*p.state.lock()).unwrap_or_default();
                    let old = last.entry(p.id.clone()).or_insert(Value::Null);
                    if let Some(d) = diff(old, &new) {
                        self.push(json!({"t":"p","id":p.id,"s":d}));
                        *old = new;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    // ---- printers ----
    pub fn load_printers(self: &Arc<Self>) {
        let cfgs: Vec<PrinterCfg> = {
            let c = self.db.0.lock();
            let mut q = c.prepare("SELECT cfg FROM printers ORDER BY pos").unwrap();
            q.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .flatten()
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        };
        for c in cfgs {
            self.start_printer(c);
        }
    }
    pub fn start_printer(self: &Arc<Self>, cfg: PrinterCfg) {
        let id = cfg.id.clone();
        let enabled = cfg.enabled;
        let p = Printer::new(self, cfg.clone(), crate::driver::build(&cfg));
        {
            let mut l = self.printers.write();
            match l.iter().position(|x| x.id == id) {
                Some(i) => {
                    l[i].cancel.cancel();
                    l[i] = p.clone();
                }
                None => l.push(p.clone()),
            }
        }
        if enabled {
            let app = self.clone();
            tokio::spawn(async move {
                let d = p.driver.clone();
                tokio::select! {
                    _ = p.cancel.cancelled() => {}
                    _ = d.run(app, p.clone()) => {}
                }
            });
        } else {
            p.offline("Turned off in settings");
        }
        self.resync();
    }
    pub fn save_printer(&self, cfg: &PrinterCfg) -> anyhow::Result<()> {
        self.db.0.lock().execute(
            "INSERT INTO printers(id,pos,cfg) VALUES(?1,(SELECT COALESCE(MAX(pos),0)+1 FROM printers),?2)
             ON CONFLICT(id) DO UPDATE SET cfg=excluded.cfg",
            rusqlite::params![cfg.id, serde_json::to_string(cfg)?],
        )?;
        Ok(())
    }
    pub fn remove_printer(&self, id: &str) -> anyhow::Result<()> {
        self.db.0.lock().execute("DELETE FROM printers WHERE id=?1", [id])?;
        let mut l = self.printers.write();
        if let Some(i) = l.iter().position(|p| p.id == id) {
            l.remove(i).cancel.cancel();
        }
        drop(l);
        self.resync();
        Ok(())
    }
    pub fn set_bed_clear(&self, p: &Printer, v: bool) {
        let _ = self.db.set(&format!("bed_clear:{}", p.id), &v);
        if v { let _ = self.db.set(&format!("bed_job:{}", p.id), &bed_job(&p.state.lock().job)); }
        p.update(|s| s.bed_clear = v);
        if v {
            self.queue_wake.notify_one();
        }
    }
}
