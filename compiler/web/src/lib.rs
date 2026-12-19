//! Runtime MCF pour le navigateur (phase 11, `docs/cibles/web.md`).
//!
//! [`WebApp`] est le cœur, testable sans navigateur : il vérifie le projet (`mcf check`), choisit
//! la `ui` racine (D59), ouvre une [`LocalSession`] (D71) et traduit chaque vue calculée en
//! **changements** ([`mcf_view::Change`]) au format JSON, que `mcf.js` applique au DOM.
//!
//! Le module [`abi`] expose ce cœur à JavaScript avec une interface écrite à la main (aucune
//! dépendance tierce) : des octets JSON dans un tampon partagé, voir son en-tête.
//!
//! Format des réponses (objet JSON) :
//!
//! - `open` refusé : `{"ok": false, "diagnostics": [...]}` (même format que `mcf check
//!   --format json`, sans les conseils) ;
//! - sinon : `{"ok": true, "changes": [...], "output": "…", "error": null}`. `output` : ce que
//!   `print` a écrit. `error` : erreur d'exécution (MCF04xx) ; l'application est alors figée
//!   (D60) et chaque appel suivant rend la même erreur sans changement.

use std::path::PathBuf;

use mcf_diagnostics::{codes, Diagnostic, SourceFile, Span};
use mcf_runtime::{LocalSession, RuntimeError};
use mcf_semantic::{check_project, Source};
use mcf_syntax::ast::{UiModule, ViewNode};
use mcf_view::{Event, NodeId, Renderer};
use serde::Deserialize;
use serde_json::{json, Value};

pub mod abi;

/// Profondeur d'appels par défaut avant MCF0406. Deux piles comptent dans un navigateur : la
/// pile WebAssembly (mémoire linéaire, 8 Mio au lien, ~6,8 Kio par appel MCF en release) et la
/// pile native du moteur JavaScript, plus petite : avec la pile par défaut de V8 (~1 Mio),
/// 900 appels passent et 1 000 débordent (mesure Node 24 du 2026-12-19). 500 garde une marge.
pub const DEFAULT_MAX_DEPTH: usize = 500;

/// Un fichier du projet, en mémoire (`.mcf`, `.uimcf` ou `.cfg`).
#[derive(Clone, Debug, Deserialize)]
pub struct WebFile {
    pub name: String,
    pub text: String,
}

/// Ce qu'il faut pour ouvrir une application.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub files: Vec<WebFile>,
    /// Composant à afficher ; par défaut la `ui` racine (vue qui commence par `Window`).
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub max_depth: Option<usize>,
}

/// Événement venu de l'affichage : l'élément est désigné par l'identifiant reçu dans un
/// changement `create`.
#[derive(Clone, Debug, Deserialize)]
pub struct EventRequest {
    pub id: u64,
    pub event: Event,
    #[serde(default)]
    pub text: Option<String>,
}

/// Application ouverte.
pub struct WebApp {
    session: LocalSession,
    renderer: Renderer,
    /// Fichiers dans l'ordre du runtime (code, puis interfaces), pour situer une erreur.
    files: Vec<SourceFile>,
    /// Erreur d'exécution : l'application est figée.
    failed: Option<Value>,
}

impl WebApp {
    /// Vérifie et ouvre le projet. `Err` : réponse JSON de refus (diagnostics).
    pub fn open(req: OpenRequest) -> Result<WebApp, Value> {
        let sources: Vec<Source> = req
            .files
            .iter()
            .map(|f| Source {
                name: f.name.clone(),
                text: f.text.clone(),
            })
            .collect();
        let mut diagnostics = Vec::new();
        let mut errors = false;
        for (s, diags) in sources.iter().zip(check_project(&sources)) {
            let file = SourceFile::new(s.name.clone(), s.text.clone());
            for d in diags.iter().filter(|d| !d.is_hint()) {
                errors |= d.is_error();
                diagnostics.push(file.to_json(d));
            }
        }
        if errors {
            return Err(json!({ "ok": false, "diagnostics": diagnostics }));
        }
        let code: Vec<&Source> = sources
            .iter()
            .filter(|s| !s.is_config() && !s.is_ui())
            .collect();
        let uis: Vec<&Source> = sources.iter().filter(|s| s.is_ui()).collect();
        let modules = code
            .iter()
            .map(|s| mcf_syntax::parse(&s.text).module)
            .collect();
        let ui: Vec<UiModule> = uis
            .iter()
            .map(|s| mcf_syntax::parse_ui(&s.text).module)
            .collect();
        let component = match req.component {
            Some(c) => c,
            None => root_component(&ui)
                .map_err(|d| json!({ "ok": false, "diagnostics": [project_json(&d)] }))?,
        };
        let files: Vec<SourceFile> = code
            .iter()
            .chain(&uis)
            .map(|s| SourceFile::new(s.name.clone(), s.text.clone()))
            .collect();
        let dirs = vec![PathBuf::new(); files.len()];
        let session = LocalSession::open(
            modules,
            ui,
            files.clone(),
            dirs,
            PathBuf::new(),
            &component,
            req.max_depth.unwrap_or(DEFAULT_MAX_DEPTH),
        );
        Ok(WebApp {
            session,
            renderer: Renderer::new(),
            files,
            failed: None,
        })
    }

    /// Recalcule la vue et rend les changements à appliquer.
    pub fn frame(&mut self) -> Value {
        if let Some(e) = &self.failed {
            return frozen(e);
        }
        let view = self.session.view();
        let output = self.session.take_output();
        match view {
            Ok(tree) => match self.renderer.update(Some(tree)) {
                Ok(changes) => json!({
                    "ok": true,
                    "changes": changes,
                    "output": output,
                    "error": null,
                }),
                Err(too_many) => {
                    let d = Diagnostic::new(
                        &codes::VIEW_TOO_LARGE,
                        Span::new(0, 0),
                        too_many.to_string(),
                    );
                    self.fail(project_json(&d), output)
                }
            },
            Err(e) => {
                let e = self.error_json(&e);
                self.fail(e, output)
            }
        }
    }

    /// Événement de l'élément `id`, puis nouvelle vue. Un élément qui n'est plus affiché
    /// (événement arrivé après un changement) est ignoré.
    pub fn event(&mut self, req: &EventRequest) -> Value {
        if let Some(e) = &self.failed {
            return frozen(e);
        }
        let Some(path) = self.renderer.path(NodeId(req.id)).map(<[usize]>::to_vec) else {
            return idle(self.session.take_output());
        };
        match self.session.dispatch(&path, req.event, req.text.as_deref()) {
            Ok(_) => self.frame(),
            Err(e) => {
                let output = self.session.take_output();
                let e = self.error_json(&e);
                self.fail(e, output)
            }
        }
    }

    /// Temps de l'hôte (`performance.now()`), puis reprise des tâches échues. Sans tâche
    /// reprise, aucun calcul de vue : `changes` est vide.
    pub fn tick(&mut self, now_ms: f64) -> Value {
        if let Some(e) = &self.failed {
            return frozen(e);
        }
        // `as` sature : un temps négatif ou NaN devient 0, et le temps ne recule jamais.
        self.session.set_time(now_ms as u64);
        match self.session.tick() {
            Ok(true) => self.frame(),
            Ok(false) => idle(self.session.take_output()),
            Err(e) => {
                let output = self.session.take_output();
                let e = self.error_json(&e);
                self.fail(e, output)
            }
        }
    }

    pub fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    fn fail(&mut self, error: Value, output: String) -> Value {
        self.failed = Some(error.clone());
        json!({ "ok": true, "changes": [], "output": output, "error": error })
    }

    fn error_json(&self, e: &RuntimeError) -> Value {
        let d = &e.diagnostic;
        let mut v = match e.file.and_then(|i| self.files.get(i)) {
            Some(file) => file.to_json(d),
            None => project_json(d),
        };
        let trace: Vec<Value> = e
            .trace
            .iter()
            .map(|t| {
                let at = t.called_at.and_then(|(i, span)| {
                    let f = self.files.get(i)?;
                    Some(format!("{}:{}", f.name, f.location(span.start).line))
                });
                json!({ "function": t.function, "at": at })
            })
            .collect();
        v["trace"] = Value::Array(trace);
        v
    }
}

fn idle(output: String) -> Value {
    json!({ "ok": true, "changes": [], "output": output, "error": null })
}

fn frozen(error: &Value) -> Value {
    json!({ "ok": true, "changes": [], "output": "", "error": error })
}

/// Diagnostic qui ne se rattache à aucun fichier.
fn project_json(d: &Diagnostic) -> Value {
    json!({
        "id": d.code.id,
        "name": d.code.name,
        "category": d.code.category,
        "severity": d.severity,
        "file": null,
        "message": d.message,
        "suggestion": d.suggestion,
        "note": d.note,
    })
}

/// La `ui` racine (D59) : le seul composant dont la vue est un `Window`.
pub fn root_component(ui: &[UiModule]) -> Result<String, Box<Diagnostic>> {
    let roots: Vec<&str> = ui
        .iter()
        .flat_map(|m| &m.components)
        .filter(|c| {
            matches!(c.view.as_deref(), Some([ViewNode::Element(e)]) if e.name.name == "Window")
        })
        .map(|c| c.name.name.as_str())
        .collect();
    match roots.as_slice() {
        [one] => Ok(one.to_string()),
        [] => Err(Box::new(
            Diagnostic::new(
                &codes::WEB_NO_ROOT,
                Span::new(0, 0),
                "aucun composant `ui` dont la vue commence par `Window`",
            )
            .suggestion("écrire `ui App { view { Window(title: \"…\") { … } } }`"),
        )),
        many => Err(Box::new(
            Diagnostic::new(
                &codes::WEB_SEVERAL_ROOTS,
                Span::new(0, 0),
                format!("plusieurs `ui` racines : {}", many.join(", ")),
            )
            .suggestion("garder un seul `Window` ; les autres composants commencent par `Box`"),
        )),
    }
}
