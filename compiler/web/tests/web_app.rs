//! Cœur du runtime web, sans navigateur : refus, choix de la racine, changements, événements,
//! minuteries, erreur qui fige l'application, interface d'appel.

use mcf_web::{abi, EventRequest, OpenRequest, WebApp, WebFile};
use serde_json::{json, Value};

const CODE: &str = "
clics: Int = 0;
etat: String = \"prêt\";
func ajouter(): Void { clics = clics + 1; }
func lent(): Void { sleep(50); etat = \"fini\"; print(\"réveil\"); }
func casser(): Void { _l: Array<Int> = []; _x: Int = _l.pop(); }
";

const UI: &str = "
import clics;
import etat;
import ajouter;
import lent;
import casser;

ui App {
    view {
        Window(title: \"Test\") {
            Text(\"Clics : \" + clics);
            Text(etat);
            Button(\"+1\", onClick: ajouter);
            Button(\"Lent\", onClick: lent);
            Button(\"Casser\", onClick: casser);
        }
    }
}
";

fn request(code: &str, ui: &str) -> OpenRequest {
    OpenRequest {
        files: vec![
            WebFile {
                name: "app.mcf".into(),
                text: code.into(),
            },
            WebFile {
                name: "app.uimcf".into(),
                text: ui.into(),
            },
        ],
        component: None,
        max_depth: Some(50),
    }
}

/// Identifiant de l'élément créé à la position `index` sous la racine, avec sa sorte.
fn created(reply: &Value, kind: &str, nth: usize) -> u64 {
    reply["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "create" && c["kind"] == kind)
        .nth(nth)
        .unwrap_or_else(|| panic!("pas de {kind} n°{nth} : {reply}"))["id"]
        .as_u64()
        .unwrap()
}

fn texts(reply: &Value) -> Vec<String> {
    reply["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["op"] == "setProp" && c["prop"] == "text")
        .map(|c| c["value"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn first_frame_creates_the_window_and_click_updates_text() {
    let mut app = WebApp::open(request(CODE, UI)).unwrap();
    let first = app.frame();
    assert_eq!(first["ok"], true);
    assert_eq!(first["error"], Value::Null);
    assert!(texts(&first).contains(&"Clics : 0".to_string()), "{first}");
    let plus = created(&first, "Button", 0);
    let after = app.event(&EventRequest {
        id: plus,
        event: mcf_view::Event::Click,
        text: None,
    });
    assert_eq!(texts(&after), ["Clics : 1"], "{after}");
    // Seul le texte a changé : aucune création.
    assert!(after["changes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["op"] == "setProp"));
}

#[test]
fn sleeping_action_resumes_with_host_time() {
    let mut app = WebApp::open(request(CODE, UI)).unwrap();
    let first = app.frame();
    let lent = created(&first, "Button", 1);
    app.tick(1000.0);
    let r = app.event(&EventRequest {
        id: lent,
        event: mcf_view::Event::Click,
        text: None,
    });
    assert!(
        texts(&r).is_empty(),
        "rien ne change avant la fin du sommeil : {r}"
    );
    let early = app.tick(1020.0);
    assert_eq!(early["changes"], json!([]));
    let late = app.tick(1060.0);
    assert_eq!(texts(&late), ["fini"], "{late}");
    assert_eq!(late["output"], "réveil\n");
}

#[test]
fn runtime_error_freezes_the_app() {
    let mut app = WebApp::open(request(CODE, UI)).unwrap();
    let first = app.frame();
    let casser = created(&first, "Button", 2);
    let r = app.event(&EventRequest {
        id: casser,
        event: mcf_view::Event::Click,
        text: None,
    });
    assert_eq!(
        r["error"]["id"].as_str().unwrap().get(..5),
        Some("MCF04"),
        "{r}"
    );
    assert_eq!(r["error"]["file"], "app.mcf");
    assert!(app.is_failed());
    let plus = created(&first, "Button", 0);
    let again = app.event(&EventRequest {
        id: plus,
        event: mcf_view::Event::Click,
        text: None,
    });
    assert_eq!(again["changes"], json!([]));
    assert_eq!(again["error"], r["error"]);
}

#[test]
fn unknown_element_id_is_ignored() {
    let mut app = WebApp::open(request(CODE, UI)).unwrap();
    app.frame();
    let r = app.event(&EventRequest {
        id: 9_999,
        event: mcf_view::Event::Click,
        text: None,
    });
    assert_eq!(r["changes"], json!([]));
    assert_eq!(r["error"], Value::Null);
}

#[test]
fn check_errors_refuse_to_open() {
    let Err(refused) = WebApp::open(request("x: Int = \"a\";", "ui App { view { Window { } } }"))
    else {
        panic!("le projet invalide a été ouvert");
    };
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["diagnostics"][0]["file"], "app.mcf");
}

#[test]
fn root_component_is_the_single_window() {
    let none = "ui A { view { Box { } } }";
    let Err(r) = WebApp::open(request("", none)) else {
        panic!()
    };
    assert_eq!(r["diagnostics"][0]["id"], "MCF0717");
    let two = "ui A { view { Window { } } }\nui B { view { Window { } } }";
    let Err(r) = WebApp::open(request("", two)) else {
        panic!()
    };
    assert_eq!(r["diagnostics"][0]["id"], "MCF0718");
    assert!(r["diagnostics"][0]["message"]
        .as_str()
        .unwrap()
        .contains("A, B"));
    // Un composant demandé explicitement n'a pas besoin de `Window`.
    let mut req = request("", none);
    req.component = Some("A".into());
    assert!(WebApp::open(req).is_ok());
}

#[test]
fn abi_round_trip() {
    let open = json!({
        "files": [{"name": "app.mcf", "text": CODE}, {"name": "app.uimcf", "text": UI}],
        "maxDepth": 50,
    });
    abi::set_input(serde_json::to_vec(&open).unwrap().as_slice());
    let len = abi::mcf_open();
    assert!(len > 0);
    let first = abi::last_output();
    assert_eq!(first["ok"], true, "{first}");
    let plus = created(&first, "Button", 0);
    abi::set_input(
        serde_json::to_vec(&json!({"id": plus, "event": "click"}))
            .unwrap()
            .as_slice(),
    );
    abi::mcf_event();
    assert_eq!(texts(&abi::last_output()), ["Clics : 1"]);
    abi::set_input(b"{pas du json");
    abi::mcf_event();
    assert_eq!(abi::last_output()["ok"], false);
}
