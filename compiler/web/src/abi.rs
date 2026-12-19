//! Interface avec JavaScript, écrite à la main (D58 : aucune dépendance tierce).
//!
//! Un seul fil, une seule application par module WebAssembly (une page = une session).
//! Les échanges passent par deux tampons d'octets JSON (UTF-8) :
//!
//! 1. JavaScript demande un tampon d'entrée de `n` octets : `ptr = mcf_input(n)`, puis y copie
//!    sa requête (`new Uint8Array(memory.buffer, ptr, n).set(bytes)`).
//! 2. Il appelle une commande : `len = mcf_open()`, `mcf_frame()`, `mcf_event()` ou
//!    `mcf_tick(now)`. La réponse est dans le tampon de sortie : `mcf_output()` donne son
//!    adresse, `len` sa longueur.
//!
//! | Commande | Entrée | Réponse |
//! |---|---|---|
//! | `mcf_open()` | [`crate::OpenRequest`] | refus (diagnostics) ou première vue |
//! | `mcf_frame()` | — | vue recalculée |
//! | `mcf_event()` | [`crate::EventRequest`] | vue après l'action |
//! | `mcf_tick(now_ms)` | — | vue si une tâche a repris, sinon aucun changement |
//!
//! Aucun bloc `unsafe` : Rust ne fait que donner l'adresse de ses propres tampons et les lire
//! entre deux appels. Seul `#[no_mangle]` (nom fixe de l'export, signalé par le lint
//! `unsafe_code`) demande de lever l'interdiction dans ce module ; il n'est mis que pour la
//! cible `wasm32`.

#![allow(unsafe_code)]

use std::cell::RefCell;

use serde_json::{json, Value};

use crate::{EventRequest, OpenRequest, WebApp};

#[derive(Default)]
struct State {
    input: Vec<u8>,
    output: Vec<u8>,
    app: Option<WebApp>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Réserve le tampon d'entrée (`len` octets, remis à zéro) et rend son adresse.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_input(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|s| {
        s.input.clear();
        s.input.resize(len, 0);
        s.input.as_mut_ptr()
    })
}

/// Adresse de la dernière réponse.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_output() -> *const u8 {
    STATE.with_borrow(|s| s.output.as_ptr())
}

/// Vérifie et ouvre le projet décrit dans le tampon d'entrée ; remplace l'application ouverte.
#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_open() -> usize {
    STATE.with_borrow_mut(|s| {
        let reply = match serde_json::from_slice::<OpenRequest>(&s.input) {
            Err(e) => bad_request(&e),
            Ok(req) => match WebApp::open(req) {
                Err(refused) => {
                    s.app = None;
                    refused
                }
                Ok(mut app) => {
                    let first = app.frame();
                    s.app = Some(app);
                    first
                }
            },
        };
        respond(s, &reply)
    })
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_frame() -> usize {
    with_app(|app, _| app.frame())
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_event() -> usize {
    with_app(
        |app, input| match serde_json::from_slice::<EventRequest>(input) {
            Ok(req) => app.event(&req),
            Err(e) => bad_request(&e),
        },
    )
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
pub extern "C" fn mcf_tick(now_ms: f64) -> usize {
    with_app(|app, _| app.tick(now_ms))
}

fn with_app(f: impl FnOnce(&mut WebApp, &[u8]) -> Value) -> usize {
    STATE.with_borrow_mut(|s| {
        let reply = match s.app.as_mut() {
            Some(app) => f(app, &s.input),
            None => json!({ "ok": false, "diagnostics": [], "message": "aucune application ouverte : appeler mcf_open" }),
        };
        respond(s, &reply)
    })
}

fn bad_request(e: &serde_json::Error) -> Value {
    json!({ "ok": false, "diagnostics": [], "message": format!("requête JSON invalide : {e}") })
}

fn respond(s: &mut State, reply: &Value) -> usize {
    s.output = serde_json::to_vec(reply).unwrap_or_default();
    s.output.len()
}

/// Dernière réponse, pour les tests natifs.
pub fn last_output() -> Value {
    STATE.with_borrow(|s| serde_json::from_slice(&s.output).unwrap_or(Value::Null))
}

/// Remplit le tampon d'entrée, pour les tests natifs.
pub fn set_input(bytes: &[u8]) {
    STATE.with_borrow_mut(|s| {
        s.input.clear();
        s.input.extend_from_slice(bytes);
    });
}
