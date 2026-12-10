//! Interfaces `.uimcf` vivantes (phase 11) : un composant `ui` devient un arbre [`Node`], et les
//! événements de l'affichage (clic, saisie) déclenchent les actions du `.uimcf`.
//!
//! [`ViewSession`] garde entre deux événements les globales, les `state` des composants et les
//! abonnements `on X => f`. Un événement s'exécute jusqu'à ce que plus aucune tâche ne puisse
//! avancer **sans attendre le temps** : un `sleep` suspend sa tâche (elle reste dans son
//! ordonnanceur) et rend la main à l'hôte, qui relance ce qui est échu avec
//! [`ViewSession::tick`]. La vue est recalculée en entier ; [`mcf_view::Renderer`] en déduit les
//! changements d'affichage. L'interface ne gèle donc plus pendant un `sleep` (D69).
//!
//! Les futures des tâches ne sont pas `Send` : toute la session vit dans un **fil de travail**
//! (à grande pile) lancé par [`ViewSession::with`] ; [`ViewSession`] n'en est que la télécommande.
//! Sans fil système (WebAssembly), [`LocalSession`] fait le même travail dans le fil de
//! l'appelant, avec le temps donné par l'hôte.
//!
//! Une vue n'a pas d'effet : rien ici n'écrit dans les globales pendant le calcul de la vue. Les
//! appels de fonctions `.mcf` dans une expression restent permis (D55), la vérification des
//! effets de bord viendra avec D56.
//!
//! Identité (D61) : un composant est identifié par sa position (parent, nom, rang d'utilisation) ;
//! son `state` suit cette identité d'un calcul à l'autre.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use mcf_diagnostics::{codes, Diagnostic, SourceFile, Span};
use mcf_syntax::ast::*;
use mcf_view::{Color, Event, Kind, Length, Node, Prop, Style, StyleValue, MAX_NODES};

use super::*;

/// Fichiers « sans code » qui portent les imports des `.uimcf` : à ajouter après les modules
/// `.mcf` pour que les imports d'une interface se résolvent comme ceux d'un `.mcf`.
pub fn ui_stub_modules(ui: &[&UiModule]) -> Vec<Module> {
    ui.iter()
        .map(|u| Module {
            items: u.imports.iter().cloned().map(Item::Import).collect(),
        })
        .collect()
}

/// Calcule la vue du composant `component` (valeurs initiales, sans événement).
///
/// `files` : les fichiers de `modules` d'abord, puis ceux de `ui` (même ordre).
pub fn render_view(
    modules: &[&Module],
    ui: &[&UiModule],
    files: &[SourceFile],
    dirs: &[PathBuf],
    root: &FsPath,
    component: &str,
) -> Result<Node, Box<RuntimeError>> {
    let stubs = ui_stub_modules(ui);
    let all: Vec<&Module> = modules.iter().copied().chain(stubs.iter()).collect();
    ViewSession::with(&all, ui, files, dirs, root, component, |session| {
        session.view()
    })
}

#[derive(Clone, Copy)]
struct Component<'v> {
    decl: &'v UiDecl,
    /// Indice du fichier dans la liste complète (code puis interfaces).
    file: usize,
}

#[derive(Clone)]
enum ActionKind<'v> {
    /// `bind value: x` : la saisie devient la valeur du `state` `x`.
    Bind(&'v str),
    /// Valeur d'un `onClick`… : appel, affectation d'un `state` ou `emit`.
    Run(&'v UiValue),
}

/// Action d'un élément, avec de quoi la rejouer plus tard : variables visibles au moment du
/// calcul de la vue (`prop`, `state`, variable de `foreach`) et composant d'origine.
#[derive(Clone)]
struct Action<'v> {
    /// Rang de l'élément dans l'arbre (parcours parent avant enfants).
    index: usize,
    event: Event,
    kind: ActionKind<'v>,
    blocks: Vec<Locals>,
    file: usize,
    table: usize,
    instance: String,
}

/// Ce que le calcul de la vue garde d'un calcul à l'autre.
struct ViewCx<'v> {
    components: HashMap<&'v str, Component<'v>>,
    ui: &'v [&'v UiModule],
    /// Nombre de fichiers `.mcf` : les interfaces viennent après.
    offset: usize,
    /// Composants en cours de calcul (le dernier est le courant).
    current: Vec<&'v UiDecl>,
    /// Instances en cours : identité par position et compteur d'utilisations de composants.
    instances: Vec<(String, usize)>,
    /// `state` de tous les composants affichés, par « instance/nom ». Partagés : une action
    /// suspendue (`sleep`) les modifie après coup, pendant qu'une autre vue est calculée.
    states: Rc<RefCell<HashMap<String, Value>>>,
    actions: Vec<Action<'v>>,
    count: usize,
    /// Plusieurs éléments à la racine : un `Box` a été ajouté devant.
    wrapped: bool,
}

impl ViewCx<'_> {
    fn instance(&self) -> &str {
        self.instances.last().map_or("", |(k, _)| k.as_str())
    }

    fn state_key(&self, name: &str) -> String {
        format!("{}/{name}", self.instance())
    }
}

#[derive(Clone)]
enum Op {
    Render,
    Event {
        index: usize,
        event: Event,
        text: Option<String>,
    },
}

enum OpOut {
    Tree(Node),
    Handled(bool),
}

type Failure = Box<RuntimeError>;

enum Cmd {
    View,
    Dispatch {
        path: Vec<usize>,
        event: Event,
        text: Option<String>,
    },
    Tick,
    TakeOutput,
}

enum Reply {
    Tree(Result<Node, Failure>),
    Handled(Result<bool, Failure>),
    Ticked(Result<bool, Failure>),
    Output(String),
}

/// Réveils traités au plus par [`ViewSession::tick`] : une tâche qui fait `sleep(0)` en boucle
/// ne doit pas empêcher l'hôte de reprendre la main.
const MAX_WAKES_PER_TICK: usize = 1_000;

fn lost() -> Failure {
    failure("la session s'est arrêtée de façon inattendue")
}

/// Télécommande d'une interface vivante (voir l'en-tête du module pour le modèle d'exécution).
pub struct ViewSession {
    tx: Sender<Cmd>,
    rx: Receiver<Reply>,
}

impl ViewSession {
    /// Ouvre une session le temps de `f`. `modules` : les `.mcf` puis les modules de
    /// [`ui_stub_modules`] (un par `.uimcf`) ; `files` et `dirs` dans le même ordre.
    pub fn with<'a, R>(
        modules: &[&'a Module],
        ui: &'a [&'a UiModule],
        files: &'a [SourceFile],
        dirs: &'a [PathBuf],
        root: &FsPath,
        component: &str,
        f: impl FnOnce(&mut ViewSession) -> R,
    ) -> R {
        std::thread::scope(|scope| {
            let (tx, worker_rx) = channel();
            let (worker_tx, rx) = channel();
            // Si le fil ne démarre pas, le canal se ferme : chaque appel rend une erreur.
            let _ = std::thread::Builder::new()
                .name("mcf-view".into())
                .stack_size(STACK_SIZE)
                .spawn_scoped(scope, move || {
                    worker(
                        modules, ui, files, dirs, root, component, &worker_rx, &worker_tx,
                    );
                });
            let mut session = ViewSession { tx, rx };
            let result = f(&mut session);
            // Fermer le canal termine le fil de travail ; la portée l'attend.
            drop(session);
            result
        })
    }

    fn call(&self, cmd: Cmd) -> Option<Reply> {
        self.tx.send(cmd).ok()?;
        self.rx.recv().ok()
    }

    /// Calcule la vue avec l'état actuel.
    pub fn view(&mut self) -> Result<Node, Failure> {
        self.call(Cmd::View).map_or_else(|| Err(lost()), reply_tree)
    }

    /// Traite un événement de l'élément désigné par `path` (indices d'enfants depuis la racine
    /// de la dernière vue calculée). `text` : saisie d'un `Input`. Rend `false` si l'élément
    /// n'écoute pas cet événement. Rappeler [`ViewSession::view`] ensuite.
    ///
    /// Rend la main dès que plus rien ne peut avancer sans attendre : une action qui dort
    /// (`sleep`) n'est pas terminée au retour ; [`ViewSession::tick`] la reprend.
    pub fn dispatch(
        &mut self,
        path: &[usize],
        event: Event,
        text: Option<&str>,
    ) -> Result<bool, Failure> {
        let cmd = Cmd::Dispatch {
            path: path.to_vec(),
            event,
            text: text.map(str::to_string),
        };
        self.call(cmd).map_or_else(|| Err(lost()), reply_handled)
    }

    /// Relance les tâches dont l'attente (`sleep`) est échue ; ne bloque jamais. Rend `true`
    /// si au moins une tâche a avancé : la vue est alors à recalculer. À appeler régulièrement
    /// par l'hôte (à chaque image, ou sur une minuterie).
    pub fn tick(&mut self) -> Result<bool, Failure> {
        self.call(Cmd::Tick)
            .map_or_else(|| Err(lost()), reply_ticked)
    }

    /// Ce que `print` a écrit depuis le dernier appel.
    pub fn take_output(&mut self) -> String {
        self.call(Cmd::TakeOutput)
            .map_or_else(String::new, reply_output)
    }
}

/// Corps du fil de travail : crée le programme, l'état partagé et l'ordonnanceur, puis traite
/// les commandes jusqu'à la fermeture du canal.
#[allow(clippy::too_many_arguments)]
fn worker<'a>(
    modules: &[&'a Module],
    ui: &'a [&'a UiModule],
    files: &'a [SourceFile],
    dirs: &'a [PathBuf],
    root: &FsPath,
    component: &str,
    commands: &Receiver<Cmd>,
    replies: &Sender<Reply>,
) {
    let mut program = Program::build(modules, files, dirs);
    program.root = root.to_path_buf();
    let mut out: Vec<u8> = Vec::new();
    let shared = new_shared(&mut out, &program, Clock::machine());
    let mut worker = Worker::new(&program, &shared, ui, modules.len(), component);
    while let Ok(cmd) = commands.recv() {
        if replies.send(worker.handle(cmd)).is_err() {
            break;
        }
    }
}

/// État partagé d'une session neuve : aucune tâche, minuteries sur `time`, sans attente réelle.
fn new_shared<'o>(out: &'o mut Vec<u8>, program: &Program<'_>, time: Clock) -> Shared<'o, Vec<u8>> {
    Shared {
        world: RefCell::new(World {
            out,
            globals: vec![None; program.globals.len()],
            tasks: Vec::new(),
            current: IDLE,
            ready: VecDeque::new(),
            timers: BTreeMap::new(),
            time,
            seq: 0,
            clock: 0,
            failure: None,
            aborted: false,
            listeners: Vec::new(),
            blocking: false,
        }),
    }
}

/// Interface vivante **dans le fil de l'appelant**, sans fil système ni horloge de la machine :
/// la forme qu'il faut à WebAssembly (navigateur), où les fils et `Instant` n'existent pas.
///
/// - Le temps vient de l'hôte : [`LocalSession::set_time`] avant [`LocalSession::tick`]
///   (navigateur : `performance.now()`). Un calcul de vue qui dort fait sauter ce temps à
///   l'échéance au lieu d'attendre.
/// - La pile est celle de l'appelant : `max_depth` borne les appels imbriqués (MCF0406) pour
///   qu'une récursion profonde soit une erreur MCF et pas un débordement de pile.
/// - Le programme et ses sources restent en mémoire **jusqu'à la fin du processus** (une page
///   web = une session) : ouvrir beaucoup de sessions dans un même processus fait grossir la
///   mémoire. Pour un hôte natif, préférer [`ViewSession`].
pub struct LocalSession {
    worker: Worker<'static, 'static, 'static>,
}

impl LocalSession {
    /// `code` : les modules `.mcf` ; `files` et `dirs` : ceux de `code` puis ceux de `ui`.
    pub fn open(
        code: Vec<Module>,
        ui: Vec<UiModule>,
        files: Vec<SourceFile>,
        dirs: Vec<PathBuf>,
        root: PathBuf,
        component: &str,
        max_depth: usize,
    ) -> LocalSession {
        let ui: &'static [UiModule] = Box::leak(ui.into_boxed_slice());
        let ui_refs: &'static [&'static UiModule] =
            Box::leak(ui.iter().collect::<Vec<_>>().into_boxed_slice());
        let stubs = ui_stub_modules(ui_refs);
        let modules: &'static [Module] = Box::leak(
            code.into_iter()
                .chain(stubs)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let module_refs: Vec<&'static Module> = modules.iter().collect();
        let files: &'static [SourceFile] = Box::leak(files.into_boxed_slice());
        let dirs: &'static [PathBuf] = Box::leak(dirs.into_boxed_slice());
        let mut program = Program::build(&module_refs, files, dirs);
        program.root = root;
        program.max_depth = max_depth.min(MAX_CALL_DEPTH);
        let program: &'static Program<'static> = Box::leak(Box::new(program));
        let out: &'static mut Vec<u8> = Box::leak(Box::default());
        let shared: &'static Shared<'static, Vec<u8>> =
            Box::leak(Box::new(new_shared(out, program, Clock::Host(0))));
        LocalSession {
            worker: Worker::new(program, shared, ui_refs, module_refs.len(), component),
        }
    }

    /// Temps de l'hôte en millisecondes (horloge monotone, origine libre). Un temps plus petit
    /// que le précédent est ignoré : le temps ne recule jamais.
    pub fn set_time(&mut self, ms: u64) {
        let mut w = self.worker.shared.world.borrow_mut();
        if let Clock::Host(t) = &mut w.time {
            *t = (*t).max(ms);
        }
    }

    /// Voir [`ViewSession::view`].
    pub fn view(&mut self) -> Result<Node, Failure> {
        reply_tree(self.worker.handle(Cmd::View))
    }

    /// Voir [`ViewSession::dispatch`].
    pub fn dispatch(
        &mut self,
        path: &[usize],
        event: Event,
        text: Option<&str>,
    ) -> Result<bool, Failure> {
        reply_handled(self.worker.handle(Cmd::Dispatch {
            path: path.to_vec(),
            event,
            text: text.map(str::to_string),
        }))
    }

    /// Voir [`ViewSession::tick`] ; le temps est celui du dernier [`LocalSession::set_time`].
    pub fn tick(&mut self) -> Result<bool, Failure> {
        reply_ticked(self.worker.handle(Cmd::Tick))
    }

    /// Ce que `print` a écrit depuis le dernier appel.
    pub fn take_output(&mut self) -> String {
        reply_output(self.worker.handle(Cmd::TakeOutput))
    }
}

fn reply_tree(r: Reply) -> Result<Node, Failure> {
    match r {
        Reply::Tree(r) => r,
        _ => Err(lost()),
    }
}

fn reply_handled(r: Reply) -> Result<bool, Failure> {
    match r {
        Reply::Handled(r) => r,
        _ => Err(lost()),
    }
}

fn reply_ticked(r: Reply) -> Result<bool, Failure> {
    match r {
        Reply::Ticked(r) => r,
        _ => Err(lost()),
    }
}

fn reply_output(r: Reply) -> String {
    match r {
        Reply::Output(text) => text,
        _ => String::new(),
    }
}

/// L'état de la session, côté fil de travail. `scheduler` garde les futures des tâches
/// suspendues d'une commande à l'autre.
struct Worker<'env, 'o, 'a> {
    program: &'env Program<'a>,
    shared: &'env Shared<'o, Vec<u8>>,
    queue: Rc<Queue<'env>>,
    scheduler: Scheduler<'env>,
    cx: Rc<RefCell<ViewCx<'a>>>,
    initialized: Rc<Cell<bool>>,
    component: String,
    tree: Option<Node>,
}

impl<'env, 'o, 'a> Worker<'env, 'o, 'a> {
    /// `modules` : nombre total de modules (code puis un par interface).
    fn new(
        program: &'env Program<'a>,
        shared: &'env Shared<'o, Vec<u8>>,
        ui: &'a [&'a UiModule],
        modules: usize,
        component: &str,
    ) -> Self {
        let offset = modules - ui.len();
        let mut cx = ViewCx {
            components: HashMap::new(),
            ui,
            offset,
            current: Vec::new(),
            instances: Vec::new(),
            states: Rc::new(RefCell::new(HashMap::new())),
            actions: Vec::new(),
            count: 0,
            wrapped: false,
        };
        for (i, u) in ui.iter().enumerate() {
            for decl in &u.components {
                cx.components.insert(
                    decl.name.name.as_str(),
                    Component {
                        decl,
                        file: offset + i,
                    },
                );
            }
        }
        Worker {
            program,
            shared,
            queue: Rc::new(RefCell::new(Vec::new())),
            scheduler: Scheduler::new(),
            cx: Rc::new(RefCell::new(cx)),
            initialized: Rc::new(Cell::new(false)),
            component: component.to_string(),
            tree: None,
        }
    }

    fn handle(&mut self, cmd: Cmd) -> Reply {
        match cmd {
            Cmd::View => Reply::Tree(match self.run_op(Op::Render, true) {
                Ok(OpOut::Tree(node)) => {
                    self.tree = Some(node.clone());
                    Ok(node)
                }
                Ok(OpOut::Handled(_)) => Err(failure("calcul de la vue : résultat inattendu")),
                Err(e) => Err(e),
            }),
            Cmd::Dispatch { path, event, text } => {
                Reply::Handled(self.dispatch(&path, event, text))
            }
            Cmd::Tick => Reply::Ticked(self.tick()),
            Cmd::TakeOutput => {
                let mut w = self.shared.world.borrow_mut();
                Reply::Output(String::from_utf8_lossy(&std::mem::take(&mut *w.out)).into_owned())
            }
        }
    }

    fn dispatch(
        &mut self,
        path: &[usize],
        event: Event,
        text: Option<String>,
    ) -> Result<bool, Failure> {
        let Some(rank) = self.tree.as_ref().and_then(|t| t.preorder_index(path)) else {
            return Ok(false);
        };
        // L'éventuel `Box` de la racine n'a pas été créé par une vue : il n'a pas d'action.
        let wrapped = self.cx.borrow().wrapped;
        let Some(index) = rank.checked_sub(usize::from(wrapped)) else {
            return Ok(false);
        };
        match self.run_op(Op::Event { index, event, text }, false)? {
            OpOut::Handled(h) => Ok(h),
            OpOut::Tree(_) => Err(failure("événement : résultat inattendu")),
        }
    }

    /// Exécute une opération dans une nouvelle tâche, jusqu'à ce que plus rien ne puisse avancer
    /// sans attendre le temps. `wait` : attendre aussi les minuteries jusqu'à la fin de
    /// l'opération (le calcul d'une vue en a besoin pour rendre un arbre).
    fn run_op(&mut self, op: Op, wait: bool) -> Result<OpOut, Failure> {
        let id = {
            let mut w = self.shared.world.borrow_mut();
            w.tasks.push(TaskSlot::new());
            w.current = w.tasks.len() - 1;
            w.current
        };
        let result: Rc<RefCell<Option<Result<OpOut, ()>>>> = Rc::new(RefCell::new(None));
        let handled: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
        let (p, shared, queue) = (self.program, self.shared, Rc::clone(&self.queue));
        let (cx, initialized) = (Rc::clone(&self.cx), Rc::clone(&self.initialized));
        let component = self.component.clone();
        let (res, hd) = (Rc::clone(&result), Rc::clone(&handled));
        let main: TaskFuture<'env> = Box::pin(async move {
            let mut it = Interp {
                calls: Vec::new(),
                p,
                shared,
                queue,
                id,
            };
            match it.step(&cx, &initialized, &component, op, &hd).await {
                Ok(out) => {
                    it.end_task(Ok(Value::Void));
                    *res.borrow_mut() = Some(Ok(out));
                }
                Err(stop) => {
                    // Une erreur arrête toutes les tâches (comme `mcf run`) et est rapportée.
                    it.end_task(Err(stop));
                    *res.borrow_mut() = Some(Err(()));
                }
            }
        });
        self.scheduler.add(id, main);
        self.scheduler.run(self.shared, &self.queue);
        loop {
            if let Some(e) = self.take_failure() {
                return Err(e);
            }
            if let Some(r) = result.borrow_mut().take() {
                return r.map_err(|()| failure("le traitement a été interrompu"));
            }
            if !wait {
                // L'action dort : l'élément l'écoutait bien, le reste viendra avec `tick`.
                return Ok(OpOut::Handled(handled.get().unwrap_or(false)));
            }
            if !self.wake(true) {
                return Err(failure("le calcul de la vue ne se termine pas"));
            }
        }
    }

    /// Reprend la prochaine tâche prête ou échue (en attendant son échéance si `blocking`).
    /// Rend `false` quand il n'y en a pas.
    fn wake(&mut self, blocking: bool) -> bool {
        let next = {
            let mut w = self.shared.world.borrow_mut();
            w.blocking = blocking;
            let pick = w.pick_next();
            w.blocking = false;
            match pick {
                Pick::Task(next) => next,
                Pick::Idle | Pick::Nothing => return false,
            }
        };
        self.shared.world.borrow_mut().current = next;
        self.scheduler.run(self.shared, &self.queue);
        true
    }

    fn tick(&mut self) -> Result<bool, Failure> {
        let mut ran = false;
        for _ in 0..MAX_WAKES_PER_TICK {
            if !self.wake(false) {
                break;
            }
            ran = true;
            if let Some(e) = self.take_failure() {
                return Err(e);
            }
        }
        Ok(ran)
    }

    /// Première erreur d'exécution depuis la dernière fois. Toutes les tâches ont été arrêtées :
    /// la session repart d'un ordonnanceur vide (les globales et les `state` sont conservés).
    fn take_failure(&mut self) -> Option<Failure> {
        let mut w = self.shared.world.borrow_mut();
        let e = w.failure.take()?;
        w.aborted = false;
        w.ready.clear();
        w.timers.clear();
        w.current = IDLE;
        Some(e)
    }
}

/// Propriété principale d'un élément (`Text("…")`).
fn main_prop(kind: Kind) -> Option<Prop> {
    match kind {
        Kind::Text => Some(Prop::Text),
        Kind::Image => Some(Prop::Source),
        Kind::Button => Some(Prop::Label),
        Kind::Input => Some(Prop::Value),
        Kind::Window | Kind::Box => None,
    }
}

impl<W: Write> Interp<'_, '_, '_, W> {
    /// Une opération de la session. Aucun emprunt de `cx` ne traverse un point de suspension
    /// hors du calcul de la vue : une action suspendue ne bloque pas le calcul suivant.
    #[allow(clippy::await_holding_refcell_ref)]
    async fn step<'v>(
        &mut self,
        cx: &Rc<RefCell<ViewCx<'v>>>,
        initialized: &Cell<bool>,
        component: &str,
        op: Op,
        handled: &Cell<Option<bool>>,
    ) -> Res<OpOut> {
        if !initialized.get() {
            self.init_globals().await?;
            initialized.set(true);
        }
        match op {
            Op::Render => {
                // Emprunt gardé pendant le calcul : `Worker::run_op` attend la fin d'une vue
                // (`wait`), donc il ne survit jamais à la commande qui l'a demandé.
                let mut cx = cx.borrow_mut();
                self.render(&mut cx, component).await.map(OpOut::Tree)
            }
            Op::Event { index, event, text } => {
                let (mut found, states): (Vec<Action<'v>>, _) = {
                    let cx = cx.borrow();
                    let found = cx
                        .actions
                        .iter()
                        .filter(|a| a.index == index && a.event == event)
                        .cloned()
                        .collect();
                    (found, Rc::clone(&cx.states))
                };
                // La liaison met à jour le `state` avant que `onChange` ne le lise.
                found.sort_by_key(|a| !matches!(a.kind, ActionKind::Bind(_)));
                handled.set(Some(!found.is_empty()));
                for a in &found {
                    self.run_action(&states, a, text.as_deref()).await?;
                }
                Ok(OpOut::Handled(!found.is_empty()))
            }
        }
    }

    async fn render<'v>(&mut self, cx: &mut ViewCx<'v>, name: &str) -> Res<Node> {
        let Some(&Component { decl, file }) = cx.components.get(name) else {
            let mut names: Vec<&str> = cx.components.keys().copied().collect();
            names.sort_unstable();
            return Err(self.error_with(
                Diagnostic::new(
                    &codes::UNKNOWN_VIEW_COMPONENT,
                    Span::new(0, 0),
                    format!("aucun composant `ui {name}` dans le projet"),
                )
                .suggestion(if names.is_empty() {
                    "le projet n'a aucun fichier `.uimcf`".to_string()
                } else {
                    format!("composants disponibles : {}", names.join(", "))
                }),
            ));
        };
        cx.count = 0;
        cx.actions.clear();
        cx.instances.clear();
        cx.instances.push(("racine".to_string(), 0));
        let nodes = self.component_nodes(cx, decl, file, Vec::new()).await;
        cx.instances.clear();
        let mut nodes = nodes?;
        cx.wrapped = nodes.len() != 1;
        if cx.wrapped {
            // Plusieurs éléments à la racine : un `Box` les réunit pour l'affichage.
            let mut root = Node::new(Kind::Box);
            root.children = nodes;
            Ok(root)
        } else {
            Ok(nodes.remove(0))
        }
    }

    /// Exécute l'action d'un élément avec les variables vues au moment du calcul de la vue.
    async fn run_action<'v>(
        &mut self,
        states: &RefCell<HashMap<String, Value>>,
        a: &Action<'v>,
        text: Option<&str>,
    ) -> Res<()> {
        self.calls.push(CallFrame {
            name: "action d'interface".to_string(),
            file: a.file,
            table: a.table,
            called_at: None,
            blocks: a.blocks.clone(),
        });
        let r = self.action_body(states, a, text).await;
        self.calls.pop();
        r
    }

    async fn action_body<'v>(
        &mut self,
        states: &RefCell<HashMap<String, Value>>,
        a: &Action<'v>,
        text: Option<&str>,
    ) -> Res<()> {
        let key = |name: &str| format!("{}/{name}", a.instance);
        match &a.kind {
            ActionKind::Bind(name) => {
                let value = Value::Str(text.unwrap_or("").into());
                states.borrow_mut().insert(key(name), value);
            }
            ActionKind::Run(UiValue::Expr(e)) => {
                // `onClick: f` désigne une fonction sans argument ; `f(x)` est un appel.
                if let Some(Entity::Func(id)) = self.entity_of(e) {
                    self.call_func(id, None, Vec::new(), None).await?;
                } else {
                    self.eval(e).await?;
                }
            }
            ActionKind::Run(UiValue::Assign { target, value, .. }) => {
                let v = self.eval(value).await?;
                match &target.kind {
                    ExprKind::Name { ident } => {
                        states.borrow_mut().insert(key(&ident.name), v);
                    }
                    _ => return Err(self.internal(target.span, "cible d'affectation inconnue")),
                }
            }
            ActionKind::Run(UiValue::Emit { event, args, span }) => {
                let values = self.eval_all(args).await?;
                self.emit(event, values, &[], false, *span).await?;
            }
            ActionKind::Run(_) => {}
        }
        Ok(())
    }

    /// Calcule la vue d'un composant avec les valeurs de `prop` données (les autres prennent
    /// leur valeur par défaut) ; ses `state` gardent leur valeur d'un calcul à l'autre.
    async fn component_nodes<'v>(
        &mut self,
        cx: &mut ViewCx<'v>,
        decl: &'v UiDecl,
        file: usize,
        args: Vec<(String, Value)>,
    ) -> Res<Vec<Node>> {
        if self.calls.len() >= MAX_CALL_DEPTH {
            return Err(self.error(
                &codes::STACK_OVERFLOW,
                decl.span,
                "composants imbriqués trop profondément",
            ));
        }
        self.calls.push(CallFrame {
            name: format!("vue `{}`", decl.name.name),
            file,
            table: self.p.roots[file],
            called_at: None,
            blocks: vec![Locals::new()],
        });
        let result = self.component_body(cx, decl, args).await;
        self.calls.pop();
        result
    }

    async fn component_body<'v>(
        &mut self,
        cx: &mut ViewCx<'v>,
        decl: &'v UiDecl,
        args: Vec<(String, Value)>,
    ) -> Res<Vec<Node>> {
        for m in &decl.members {
            let value = if m.kind == UiMemberKind::State {
                let key = cx.state_key(&m.name.name);
                let known = cx.states.borrow().get(&key).cloned();
                match known {
                    Some(v) => v,
                    None => {
                        let v = match &m.init {
                            Some(init) => self.eval(init).await?,
                            None => return Err(self.internal(m.span, "`state` sans valeur")),
                        };
                        cx.states.borrow_mut().insert(key, v.clone());
                        v
                    }
                }
            } else {
                let given = args
                    .iter()
                    .find(|(n, _)| *n == m.name.name)
                    .map(|(_, v)| v.clone());
                match (given, &m.init) {
                    (Some(v), _) => v,
                    (None, Some(init)) => self.eval(init).await?,
                    (None, None) => {
                        return Err(self.error_with(
                            Diagnostic::new(
                                &codes::UNKNOWN_VIEW_COMPONENT,
                                m.span,
                                format!("la `prop` `{}` n'a pas de valeur", m.name.name),
                            )
                            .suggestion(
                                "lui donner une valeur par défaut pour afficher le composant seul",
                            ),
                        ));
                    }
                }
            };
            self.declare_local(&m.name.name, Some(value));
        }
        let Some(view) = &decl.view else {
            return Ok(Vec::new());
        };
        cx.current.push(decl);
        let nodes = self.view_nodes(cx, view).await;
        cx.current.pop();
        nodes
    }

    async fn view_nodes<'v>(
        &mut self,
        cx: &mut ViewCx<'v>,
        nodes: &'v [ViewNode],
    ) -> Res<Vec<Node>> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                ViewNode::Element(el) => out.extend(self.element(cx, el).await?),
                ViewNode::If(i) => {
                    if self.eval_bool(&i.cond).await? {
                        out.extend(Box::pin(self.scoped(cx, &i.then_nodes)).await?);
                    } else if let Some(e) = &i.else_nodes {
                        out.extend(Box::pin(self.scoped(cx, e)).await?);
                    }
                }
                ViewNode::Foreach(f) => {
                    let items: Vec<Value> = match self.eval(&f.iter).await? {
                        Value::Array(a) => a.borrow().clone(),
                        Value::Map(m) => m.borrow().iter().map(|(k, _)| k.clone()).collect(),
                        _ => {
                            return Err(self
                                .internal(f.iter.span, "`foreach` sur une valeur non parcourable"))
                        }
                    };
                    for item in items {
                        self.push_block();
                        self.declare_local(&f.binding.name, Some(item));
                        let r = Box::pin(self.view_nodes(cx, &f.body)).await;
                        self.pop_block();
                        out.extend(r?);
                    }
                }
            }
        }
        Ok(out)
    }

    async fn scoped<'v>(&mut self, cx: &mut ViewCx<'v>, nodes: &'v [ViewNode]) -> Res<Vec<Node>> {
        self.push_block();
        let r = self.view_nodes(cx, nodes).await;
        self.pop_block();
        r
    }

    fn push_block(&mut self) {
        self.calls
            .last_mut()
            .expect("appel en cours")
            .blocks
            .push(Locals::new());
    }

    fn pop_block(&mut self) {
        self.calls.last_mut().expect("appel en cours").blocks.pop();
    }

    async fn text_of(&mut self, expr: &Expr) -> Res<String> {
        let v = self.eval(expr).await?;
        Ok(display(&v, &self.p.types))
    }

    fn record<'v>(&self, cx: &mut ViewCx<'v>, index: usize, event: Event, kind: ActionKind<'v>) {
        let frame = self.frame();
        cx.actions.push(Action {
            index,
            event,
            kind,
            blocks: frame.blocks.clone(),
            file: frame.file,
            table: frame.table,
            instance: cx.instance().to_string(),
        });
    }

    async fn element<'v>(&mut self, cx: &mut ViewCx<'v>, el: &'v Element) -> Res<Vec<Node>> {
        let Some(kind) = Kind::from_name(&el.name.name) else {
            return self.use_component(cx, el).await;
        };
        // Rang de l'élément : parent avant enfants, comme `Node::preorder_index`.
        let index = cx.count;
        cx.count += 1;
        if cx.count > MAX_NODES {
            return Err(self.error(
                &codes::VIEW_TOO_LARGE,
                el.span,
                format!("la vue dépasse {MAX_NODES} éléments"),
            ));
        }
        let mut node = Node::new(kind);
        if let (Some(prop), Some(expr)) = (main_prop(kind), el.positional.first()) {
            node.props.insert(prop, self.text_of(expr).await?);
        }
        // Style nommé d'abord, propriétés de l'élément ensuite (D54).
        for p in el.props.iter().filter(|p| p.name.name == "style") {
            if let UiValue::Expr(Expr {
                kind: ExprKind::Name { ident },
                ..
            }) = &p.value
            {
                self.apply_named_style(cx, &ident.name, &mut node).await?;
            }
        }
        for p in &el.props {
            let name = p.name.name.as_str();
            if name == "style" {
                continue;
            }
            if let Some(event) = Event::from_name(name) {
                node.events.insert(event);
                self.record(cx, index, event, ActionKind::Run(&p.value));
            } else if let Some(prop) = Prop::from_name(name) {
                if let UiValue::Expr(e) = &p.value {
                    node.props.insert(prop, self.text_of(e).await?);
                    if p.bind {
                        if let ExprKind::Name { ident } = &e.kind {
                            node.events.insert(Event::Change);
                            self.record(cx, index, Event::Change, ActionKind::Bind(&ident.name));
                        }
                    }
                }
            } else if let Some(style) = Style::from_name(name) {
                let value = self.style_value(style, &p.value).await?;
                node.style.insert(style, value);
            }
        }
        if let Some(children) = &el.children {
            node.children = Box::pin(self.view_nodes(cx, children)).await?;
        }
        Ok(vec![node])
    }

    async fn use_component<'v>(&mut self, cx: &mut ViewCx<'v>, el: &'v Element) -> Res<Vec<Node>> {
        let Some(&Component { decl, file }) = cx.components.get(el.name.name.as_str()) else {
            return Err(self.internal(el.span, "composant inconnu dans une vue vérifiée"));
        };
        let mut args = Vec::new();
        for p in &el.props {
            if let UiValue::Expr(e) = &p.value {
                args.push((p.name.name.clone(), self.eval(e).await?));
            }
        }
        // Identité par position : parent, nom et rang d'utilisation dans ce parent.
        let child = {
            let (parent, counter) = cx.instances.last_mut().expect("instance en cours");
            *counter += 1;
            format!("{parent}/{}#{counter}", decl.name.name)
        };
        cx.instances.push((child, 0));
        let r = Box::pin(self.component_nodes(cx, decl, file, args)).await;
        cx.instances.pop();
        r
    }

    async fn apply_named_style<'v>(
        &mut self,
        cx: &mut ViewCx<'v>,
        name: &str,
        node: &mut Node,
    ) -> Res<()> {
        let module = cx.ui[self.frame().file - cx.offset];
        let found = cx
            .current
            .last()
            .and_then(|d| d.styles.iter().find(|s| s.name.name == name))
            .or_else(|| module.styles.iter().find(|s| s.name.name == name));
        let Some(decl) = found else {
            return Err(self.internal(Span::new(0, 0), "style inconnu dans une vue vérifiée"));
        };
        for p in &decl.props {
            if let Some(style) = Style::from_name(&p.name.name) {
                let value = self.style_value(style, &p.value).await?;
                node.style.insert(style, value);
            }
        }
        Ok(())
    }

    async fn style_value(&mut self, style: Style, value: &UiValue) -> Res<StyleValue> {
        let span = value.span();
        match style {
            Style::Background | Style::Color | Style::BorderColor => {
                let text = match value {
                    UiValue::Color { hex, .. } => format!("#{hex}"),
                    UiValue::Expr(e) => self.text_of(e).await?,
                    _ => return Err(self.internal(span, "couleur attendue")),
                };
                Color::parse(&text).map(StyleValue::Color).ok_or_else(|| {
                    self.error_with(
                        Diagnostic::new(
                            &codes::INVALID_VIEW_COLOR,
                            span,
                            format!("`{text}` n'est pas une couleur"),
                        )
                        .suggestion("écrire `#rgb`, `#rgba`, `#rrggbb` ou `#rrggbbaa`"),
                    )
                })
            }
            Style::FontWeight => {
                let n = self.int_of(value).await?;
                if (100..=900).contains(&n) {
                    Ok(StyleValue::Weight(n as u16))
                } else {
                    Err(self.out_of_range(span, "`fontWeight`", "100 à 900", n))
                }
            }
            Style::Opacity => {
                let x = match value {
                    UiValue::Expr(e) => match self.eval(e).await? {
                        Value::Int(n) => n as f64,
                        Value::Float(f) => f,
                        _ => return Err(self.internal(span, "nombre attendu")),
                    },
                    _ => return Err(self.internal(span, "nombre attendu")),
                };
                if (0.0..=1.0).contains(&x) {
                    Ok(StyleValue::Opacity(x))
                } else {
                    Err(self.out_of_range(span, "`opacity`", "0 à 1", x))
                }
            }
            Style::Grow => {
                let n = self.int_of(value).await?;
                if n >= 0 {
                    Ok(StyleValue::Grow(n))
                } else {
                    Err(self.out_of_range(span, "`grow`", "0 ou plus", n))
                }
            }
            Style::Visible => match value {
                UiValue::Expr(e) => match self.eval(e).await? {
                    Value::Bool(b) => Ok(StyleValue::Bool(b)),
                    _ => Err(self.internal(span, "booléen attendu")),
                },
                _ => Err(self.internal(span, "booléen attendu")),
            },
            Style::Layout | Style::Align | Style::Justify | Style::TextAlign | Style::Overflow => {
                match value {
                    UiValue::Expr(Expr {
                        kind: ExprKind::Name { ident },
                        ..
                    }) => Ok(StyleValue::Word(ident.name.clone())),
                    _ => Err(self.internal(span, "mot attendu")),
                }
            }
            // Toutes les autres propriétés sont des longueurs.
            _ => match value {
                UiValue::Percent { value, .. } => Ok(StyleValue::Length(Length::Percent(*value))),
                _ => Ok(StyleValue::Length(Length::Px(self.int_of(value).await?))),
            },
        }
    }

    async fn int_of(&mut self, value: &UiValue) -> Res<i64> {
        match value {
            UiValue::Expr(e) => match self.eval(e).await? {
                Value::Int(n) => Ok(n),
                _ => Err(self.internal(e.span, "entier attendu")),
            },
            other => Err(self.internal(other.span(), "entier attendu")),
        }
    }

    fn out_of_range(
        &self,
        span: Span,
        what: &str,
        range: &str,
        got: impl std::fmt::Display,
    ) -> Stop {
        self.error_with(
            Diagnostic::new(
                &codes::VIEW_VALUE_OUT_OF_RANGE,
                span,
                format!("{what} vaut {got} : {range} attendu"),
            )
            .suggestion("borner la valeur calculée avant de l'utiliser"),
        )
    }
}
