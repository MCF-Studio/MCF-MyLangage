//! Session locale (WebAssembly) : même comportement que `ViewSession`, sans fil système ; le
//! temps vient de l'hôte et la profondeur d'appels est bornée par l'hôte.

use std::path::PathBuf;

use mcf_diagnostics::SourceFile;
use mcf_runtime::LocalSession;
use mcf_view::{Event, Node, Prop};

fn open(code: &str, ui: &str, max_depth: usize) -> LocalSession {
    LocalSession::open(
        vec![mcf_syntax::parse(code).module],
        vec![mcf_syntax::parse_ui(ui).module],
        vec![
            SourceFile::new("a.mcf", code),
            SourceFile::new("b.uimcf", ui),
        ],
        vec![PathBuf::new(), PathBuf::new()],
        PathBuf::new(),
        "Page",
        max_depth,
    )
}

fn text_at(tree: &Node, path: &[usize]) -> String {
    let mut n = tree;
    for &i in path {
        n = &n.children[i];
    }
    n.props.get(&Prop::Text).cloned().unwrap_or_default()
}

const SLEEP_CODE: &str = "
etat: String = \"avant\";
func lent(): Void { sleep(60); print(\"réveil\"); etat = \"après\"; }
";

const SLEEP_UI: &str = "
import etat;
import lent;

ui Page {
    view {
        Box {
            Text(etat);
            Button(\"Go\", onClick: lent);
        }
    }
}
";

#[test]
fn host_time_drives_sleeping_actions() {
    let mut s = open(SLEEP_CODE, SLEEP_UI, 1_000);
    s.set_time(1_000);
    assert_eq!(text_at(&s.view().unwrap(), &[0]), "avant");
    assert!(s.dispatch(&[1], Event::Click, None).unwrap());
    assert_eq!(text_at(&s.view().unwrap(), &[0]), "avant");

    // Aucune horloge de la machine : sans nouveau temps de l'hôte, rien n'est échu.
    std::thread::sleep(std::time::Duration::from_millis(80));
    assert!(!s.tick().unwrap(), "le temps de l'hôte n'a pas avancé");
    s.set_time(1_059);
    assert!(!s.tick().unwrap(), "59 ms < 60 ms");

    // Le temps ne recule jamais : un temps plus petit est ignoré.
    s.set_time(10);
    s.set_time(1_060);
    assert!(s.tick().unwrap());
    assert_eq!(text_at(&s.view().unwrap(), &[0]), "après");
    assert_eq!(s.take_output(), "réveil\n");
    assert!(!s.tick().unwrap(), "plus rien en attente");
}

#[test]
fn view_that_sleeps_jumps_host_time_instead_of_waiting() {
    let code = "
func titre(): String { sleep(5000); return \"prêt\"; }
";
    let ui = "
import titre;

ui Page {
    view { Text(titre()); }
}
";
    let mut s = open(code, ui, 1_000);
    let started = std::time::Instant::now();
    assert_eq!(text_at(&s.view().unwrap(), &[]), "prêt");
    assert!(started.elapsed() < std::time::Duration::from_millis(1_000));
}

#[test]
fn deep_recursion_is_an_mcf_error_within_the_host_limit() {
    let code = "
n: Int = 0;
func descendre(k: Int): Int { if (k == 0) then { return 0; } return 1 + descendre(k - 1); }
func lancer(): Void { n = descendre(100000); }
func peu(): Void { n = descendre(10); }
";
    let ui = "
import n;
import lancer;
import peu;

ui Page {
    view {
        Box {
            Text(\"n = \" + n);
            Button(\"Trop\", onClick: lancer);
            Button(\"Peu\", onClick: peu);
        }
    }
}
";
    // Petite limite : le test tourne sur la pile ordinaire d'un fil de test (2 Mio), et un appel
    // MCF prend environ 35 Kio de pile en debug (6,8 Kio en release, mesure du 2026-12-11).
    let mut s = open(code, ui, 20);
    s.view().unwrap();
    let err = s.dispatch(&[1], Event::Click, None).unwrap_err();
    assert_eq!(err.diagnostic.code.id, "MCF0406");
    assert!(
        err.diagnostic.message.contains("20"),
        "{}",
        err.diagnostic.message
    );

    // La session survit à l'erreur et reste utilisable.
    assert!(s.dispatch(&[2], Event::Click, None).unwrap());
    assert_eq!(text_at(&s.view().unwrap(), &[0]), "n = 10");
}
