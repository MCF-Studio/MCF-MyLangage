//! Serveur local de l'atelier (`mcf studio <dossier>`, ou `mcf view <dossier> --serve`) :
//! onglet **Aperçu** (interface vivante) et onglet **Code** (éditeur des fichiers du projet).
//!
//! Sécurité (outil de développement, pas un serveur de production) :
//!
//! - écoute **127.0.0.1 seulement**, une requête à la fois ;
//! - chaque adresse porte une clé aléatoire (`?k=…`) : une autre page web ouverte dans le
//!   navigateur ne peut ni lire le code, ni envoyer d'événement, ni écrire un fichier ;
//! - l'en-tête `Host` doit être `127.0.0.1:<port>` ou `localhost:<port>` (pas de rebinding
//!   DNS) ; une requête `POST` venue d'une autre origine est refusée ;
//! - l'éditeur n'écrit que des fichiers `.mcf`, `.uimcf` ou `.cfg`, par un chemin relatif
//!   **dans** le dossier du projet (pas de `..`, pas de fichier caché, pas de lien qui sort).
//!
//! Après un enregistrement, le projet est relu et vérifié, puis une nouvelle session remplace
//! l'ancienne : l'aperçu repart des valeurs initiales. Si le projet a des erreurs, l'aperçu les
//! affiche et l'éditeur reste utilisable.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use mcf_diagnostics::SourceFile;
use mcf_runtime::ViewSession;
use mcf_semantic::{check_project, Source};
use mcf_view::Event;
use serde_json::{json, Value};

use crate::{live, studio_page};

/// Taille maximale d'un fichier enregistré par l'éditeur.
const MAX_FILE: usize = 1024 * 1024;
/// Taille maximale d'une demande de vérification (tous les fichiers ouverts).
const MAX_CHECK: usize = 8 * 1024 * 1024;
/// Ce que `print` a écrit, gardé pour la console de l'atelier.
const MAX_CONSOLE: usize = 256 * 1024;

const EDITABLE: &[&str] = &["mcf", "uimcf", "cfg"];

#[derive(serde::Deserialize)]
struct EventRequest {
    path: Vec<usize>,
    event: Event,
    text: Option<String>,
}

#[derive(serde::Deserialize)]
struct FileBody {
    name: String,
    text: String,
}

#[derive(serde::Deserialize)]
struct CheckRequest {
    files: Vec<FileBody>,
}

fn random_key() -> String {
    let mut key = String::new();
    for _ in 0..2 {
        key.push_str(&format!(
            "{:016x}",
            RandomState::new().build_hasher().finish()
        ));
    }
    key
}

struct Server {
    listener: TcpListener,
    key: String,
    port: u16,
    /// Dossier du projet.
    root: PathBuf,
    component: Option<String>,
    /// Ce que `print` a écrit depuis le lancement (les plus anciens octets sont oubliés).
    console: String,
    /// Octets oubliés au début de `console`.
    console_base: usize,
}

/// Ce que fait la boucle après une requête.
enum After {
    Continue,
    /// Fichier enregistré : relire le projet et ouvrir une nouvelle session.
    Reload,
}

/// Projet relu sur le disque.
struct Loaded {
    sources: Vec<Source>,
    /// Diagnostics (erreurs et avertissements) au format de l'éditeur.
    problems: Vec<Value>,
    errors: usize,
}

pub fn studio(target: &Path, component: Option<String>, port: u16) -> ExitCode {
    let root = if target.is_file() {
        target.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        target.to_path_buf()
    };
    let root = if root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        root
    };
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("mcf studio : serveur impossible : {e}");
            return ExitCode::from(2);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let mut server = Server {
        listener,
        key: random_key(),
        port,
        root,
        component,
        console: String::new(),
        console_base: 0,
    };
    eprintln!(
        "atelier MCF : http://127.0.0.1:{}/?k={}",
        server.port, server.key
    );
    eprintln!("(Ctrl+C pour arrêter)");
    loop {
        let loaded = match server.load() {
            Ok(l) => l,
            Err(e) => {
                eprintln!("mcf studio : impossible de lire le projet : {e}");
                return ExitCode::from(2);
            }
        };
        let result = if loaded.errors > 0 {
            eprintln!(
                "{} erreur(s) : l'aperçu attend une correction",
                loaded.errors
            );
            server.serve(None, &loaded.problems)
        } else {
            server.run_session(&loaded)
        };
        if let Err(e) = result {
            eprintln!("mcf studio : {e}");
            return ExitCode::from(2);
        }
    }
}

impl Server {
    /// Fichiers du projet, nommés par leur chemin depuis la racine du projet (`/`).
    fn read_files(&self) -> std::io::Result<Vec<(String, PathBuf)>> {
        let mut paths = Vec::new();
        crate::collect_sources(&self.root, &mut paths)?;
        paths.sort();
        paths.dedup();
        Ok(paths
            .into_iter()
            .map(|p| {
                let rel = p.strip_prefix(&self.root).unwrap_or(&p);
                (rel.to_string_lossy().replace('\\', "/"), p)
            })
            .collect())
    }

    fn load(&self) -> std::io::Result<Loaded> {
        let mut sources = Vec::new();
        for (_, path) in self.read_files()? {
            let text = std::fs::read_to_string(&path)?;
            sources.push(Source {
                name: path.to_string_lossy().replace('\\', "/"),
                text: text.strip_prefix('\u{feff}').unwrap_or(&text).to_string(),
            });
        }
        let (problems, errors) = self.problems(&sources);
        Ok(Loaded {
            sources,
            problems,
            errors,
        })
    }

    /// Diagnostics d'un projet, fichiers nommés depuis la racine.
    fn problems(&self, sources: &[Source]) -> (Vec<Value>, usize) {
        let mut out = Vec::new();
        let mut errors = 0;
        for (s, diags) in sources.iter().zip(check_project(sources)) {
            let file = SourceFile::new(self.relative(&s.name), s.text.clone());
            for d in diags.iter().filter(|d| !d.is_hint()) {
                errors += usize::from(d.is_error());
                out.push(file.to_json(d));
            }
        }
        (out, errors)
    }

    fn relative(&self, name: &str) -> String {
        let root = self.root.to_string_lossy().replace('\\', "/");
        name.strip_prefix(&root)
            .map(|r| r.trim_start_matches('/'))
            .unwrap_or(name)
            .to_string()
    }

    /// Ouvre une session sur le projet vérifié et sert les requêtes jusqu'au prochain
    /// enregistrement.
    fn run_session(&mut self, loaded: &Loaded) -> std::io::Result<()> {
        let sources = &loaded.sources;
        let code: Vec<&Source> = sources
            .iter()
            .filter(|s| !s.is_config() && !s.is_ui())
            .collect();
        let uis: Vec<&Source> = sources.iter().filter(|s| s.is_ui()).collect();
        let code_parsed: Vec<_> = code.iter().map(|s| mcf_syntax::parse(&s.text)).collect();
        let ui_parsed: Vec<_> = uis.iter().map(|s| mcf_syntax::parse_ui(&s.text)).collect();
        let modules: Vec<_> = code_parsed.iter().map(|p| &p.module).collect();
        let ui_modules: Vec<_> = ui_parsed.iter().map(|p| &p.module).collect();
        let Some(component) = self
            .component
            .clone()
            .or_else(|| default_component(&ui_modules))
        else {
            let none = vec![json!({
                "file": null,
                "id": "MCF0418",
                "severity": "error",
                "message": "aucun composant `ui` dans le projet : créer un fichier .uimcf",
            })];
            return self.serve(None, &none);
        };
        let ordered: Vec<SourceFile> = code
            .iter()
            .chain(&uis)
            .map(|s| SourceFile::new(s.name.clone(), s.text.clone()))
            .collect();
        let dirs: Vec<PathBuf> = ordered
            .iter()
            .map(|f| {
                Path::new(&f.name)
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default()
            })
            .collect();
        let stubs = mcf_runtime::ui_stub_modules(&ui_modules);
        let all: Vec<_> = modules.iter().copied().chain(stubs.iter()).collect();
        let root = self.root.clone();
        eprintln!("aperçu : composant `{component}`");
        ViewSession::with(
            &all,
            &ui_modules,
            &ordered,
            &dirs,
            &root,
            &component,
            |session| self.serve(Some(session), &[]),
        )
    }

    /// Sert les requêtes jusqu'à un enregistrement (`Ok`) ou une erreur du serveur.
    fn serve(
        &mut self,
        mut session: Option<&mut ViewSession>,
        problems: &[Value],
    ) -> std::io::Result<()> {
        loop {
            let (stream, _) = self.listener.accept()?;
            match self.handle(stream, session.as_deref_mut(), problems) {
                Ok(After::Reload) => return Ok(()),
                Ok(After::Continue) | Err(_) => {}
            }
        }
    }

    fn print_output(&mut self, session: &mut ViewSession) {
        let printed = session.take_output();
        if printed.is_empty() {
            return;
        }
        print!("{printed}");
        self.console.push_str(&printed);
        if self.console.len() > MAX_CONSOLE {
            let mut cut = self.console.len() - MAX_CONSOLE / 2;
            while !self.console.is_char_boundary(cut) {
                cut += 1;
            }
            self.console.drain(..cut);
            self.console_base += cut;
        }
    }

    fn view_json(&mut self, session: Option<&mut ViewSession>, problems: &[Value]) -> String {
        let Some(session) = session else {
            return json!({ "broken": problems }).to_string();
        };
        let reply = match session.view() {
            Ok(tree) => json!({ "tree": live::live_json(&tree, false) }).to_string(),
            Err(e) => error_json(&e),
        };
        self.print_output(session);
        reply
    }

    fn handle(
        &mut self,
        mut stream: TcpStream,
        session: Option<&mut ViewSession>,
        problems: &[Value],
    ) -> std::io::Result<After> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let (method, target) = (method.to_string(), target.to_string());
        let mut length = 0usize;
        let mut host = String::new();
        let mut origin = None;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header)?;
            let header = header.trim();
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':') {
                let value = value.trim();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.parse().unwrap_or(usize::MAX);
                } else if name.eq_ignore_ascii_case("host") {
                    host = value.to_string();
                } else if name.eq_ignore_ascii_case("origin") {
                    origin = Some(value.to_string());
                }
            }
        }
        let port = self.port;
        let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        if !hosts.contains(&host) {
            respond(&mut stream, "403 Forbidden", "text/plain", "hôte refusé")?;
            return Ok(After::Continue);
        }
        if let Some(o) = &origin {
            if !hosts.iter().any(|h| *o == format!("http://{h}")) {
                respond(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain",
                    "origine refusée",
                )?;
                return Ok(After::Continue);
            }
        }
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let params: Vec<(&str, &str)> =
            query.split('&').filter_map(|p| p.split_once('=')).collect();
        let param = |name: &str| params.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
        if param("k") != Some(self.key.as_str()) {
            respond(&mut stream, "403 Forbidden", "text/plain", "clé invalide")?;
            return Ok(After::Continue);
        }
        let limit = match path {
            "/event" => 64 * 1024,
            "/save" => MAX_FILE + 4096,
            "/check" => MAX_CHECK,
            _ => 0,
        };
        let body = if method == "POST" {
            if length > limit {
                respond(
                    &mut stream,
                    "413 Payload Too Large",
                    "text/plain",
                    "trop gros",
                )?;
                return Ok(After::Continue);
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body)?;
            body
        } else {
            Vec::new()
        };
        let json_ok = |stream: &mut TcpStream, body: &str| {
            respond(stream, "200 OK", "application/json", body)
        };
        match (method.as_str(), path) {
            ("GET", "/") => {
                let title = self.root.display().to_string();
                respond(
                    &mut stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    &studio_page::page(&title, &self.key),
                )?;
            }
            ("GET", "/preview") => respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &live::live_page("Aperçu", &self.key),
            )?,
            ("GET", "/view") => {
                let body = self.view_json(session, problems);
                json_ok(&mut stream, &body)?;
            }
            ("GET", "/tick") => {
                // Reprend les actions dont le `sleep` est échu ; rien de neuf : réponse minimale.
                let body = match session {
                    None => json!({ "idle": true }).to_string(),
                    Some(session) => match session.tick() {
                        Ok(true) => self.view_json(Some(session), problems),
                        Ok(false) => json!({ "idle": true }).to_string(),
                        Err(e) => error_json(&e),
                    },
                };
                json_ok(&mut stream, &body)?;
            }
            ("POST", "/event") => {
                let body = match (session, serde_json::from_slice::<EventRequest>(&body)) {
                    (None, _) => json!({ "broken": problems }).to_string(),
                    (Some(session), Ok(req)) => {
                        match session.dispatch(&req.path, req.event, req.text.as_deref()) {
                            Ok(_) => self.view_json(Some(session), problems),
                            Err(e) => {
                                self.print_output(session);
                                error_json(&e)
                            }
                        }
                    }
                    (Some(_), Err(_)) => json!({ "error": "événement illisible" }).to_string(),
                };
                json_ok(&mut stream, &body)?;
            }
            ("GET", "/console") => {
                let from: usize = param("from").and_then(|v| v.parse().ok()).unwrap_or(0);
                let start = from.saturating_sub(self.console_base);
                let mut start = start.min(self.console.len());
                while !self.console.is_char_boundary(start) {
                    start += 1;
                }
                let body = json!({
                    "text": &self.console[start..],
                    "end": self.console_base + self.console.len(),
                });
                json_ok(&mut stream, &body.to_string())?;
            }
            ("GET", "/files") => {
                let mut files = Vec::new();
                for (name, p) in self.read_files()? {
                    let text = std::fs::read_to_string(&p).unwrap_or_default();
                    let text = text
                        .strip_prefix('\u{feff}')
                        .unwrap_or(&text)
                        .replace("\r\n", "\n");
                    files.push(json!({ "name": name, "text": text }));
                }
                json_ok(
                    &mut stream,
                    &json!({ "files": files, "problems": problems }).to_string(),
                )?;
            }
            ("POST", "/check") => {
                let body = match serde_json::from_slice::<CheckRequest>(&body) {
                    Ok(req) => {
                        let sources: Vec<Source> = req
                            .files
                            .into_iter()
                            .map(|f| Source {
                                name: f.name,
                                text: f.text,
                            })
                            .collect();
                        // Noms déjà relatifs : `relative` les laisse tels quels.
                        let (problems, errors) = self.problems(&sources);
                        json!({ "problems": problems, "errors": errors })
                    }
                    Err(_) => json!({ "error": "demande illisible" }),
                };
                json_ok(&mut stream, &body.to_string())?;
            }
            ("POST", "/save") => {
                let reply = match serde_json::from_slice::<FileBody>(&body) {
                    Ok(f) => match self.save(&f.name, &f.text) {
                        Ok(()) => {
                            eprintln!("enregistré : {}", f.name);
                            json_ok(&mut stream, &json!({ "saved": f.name }).to_string())?;
                            return Ok(After::Reload);
                        }
                        Err(message) => json!({ "error": message }),
                    },
                    Err(_) => json!({ "error": "demande illisible" }),
                };
                json_ok(&mut stream, &reply.to_string())?;
            }
            _ => respond(&mut stream, "404 Not Found", "text/plain", "introuvable")?,
        }
        Ok(After::Continue)
    }

    /// Écrit un fichier du projet (voir les règles en tête du module).
    fn save(&self, name: &str, text: &str) -> Result<(), String> {
        let rel = safe_relative(name)?;
        if text.len() > MAX_FILE {
            return Err("fichier trop gros (1 Mio au plus)".into());
        }
        let path = self.root.join(&rel);
        let parent = path.parent().ok_or("chemin invalide")?;
        let root = self
            .root
            .canonicalize()
            .map_err(|e| format!("dossier du projet illisible : {e}"))?;
        let real_parent = parent
            .canonicalize()
            .map_err(|_| "le dossier de ce fichier n'existe pas".to_string())?;
        if !real_parent.starts_with(&root) {
            return Err("le fichier sortirait du dossier du projet".into());
        }
        if path.is_symlink() {
            return Err("refusé : ce fichier est un lien".into());
        }
        // Garder les fins de ligne du fichier existant (CRLF sous Windows).
        let crlf = std::fs::read_to_string(&path).is_ok_and(|old| old.contains("\r\n"));
        let content = if crlf {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text.to_string()
        };
        // Écriture dans un fichier voisin puis renommage : jamais de fichier à moitié écrit.
        // Le fichier temporaire a un nom aléatoire et il est créé en mode exclusif
        // (`create_new`) : un fichier ou un lien déjà présent à cet endroit n'est jamais suivi.
        let base = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (tmp, mut file) = (0..8)
            .find_map(|_| {
                let tmp = parent.join(format!(".{base}.{}.mcf-tmp", &random_key()[..16]));
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
                    .ok()
                    .map(|f| (tmp, f))
            })
            .ok_or("écriture impossible : fichier temporaire impossible à créer")?;
        let written = file
            .write_all(content.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("écriture impossible : {e}"));
        }
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("écriture impossible : {e}")
        })
    }
}

/// Chemin relatif sûr vers un fichier source : composants simples (lettres, chiffres, `_`,
/// `-`, `.`, espace), aucun fichier caché, extension `.mcf`, `.uimcf` ou `.cfg`.
fn safe_relative(name: &str) -> Result<PathBuf, String> {
    let refused = || format!("nom refusé : `{name}`");
    if name.is_empty() || name.len() > 200 {
        return Err(refused());
    }
    let path = Path::new(name);
    let mut out = PathBuf::new();
    for c in path.components() {
        let Component::Normal(part) = c else {
            return Err(refused());
        };
        let part = part.to_str().ok_or_else(refused)?;
        let ok = !part.starts_with('.')
            && !part.ends_with(' ')
            && part
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | ' '));
        if !ok {
            return Err(refused());
        }
        out.push(part);
    }
    let ext_ok = out
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EDITABLE.contains(&e));
    if !ext_ok {
        return Err(format!(
            "`{name}` : seuls les fichiers .mcf, .uimcf et .cfg s'éditent ici"
        ));
    }
    Ok(out)
}

/// La `ui` racine (vue qui commence par `Window`), sinon le premier composant.
fn default_component(ui: &[&mcf_syntax::ast::UiModule]) -> Option<String> {
    let all: Vec<_> = ui.iter().flat_map(|m| &m.components).collect();
    all.iter()
        .find(|c| {
            matches!(c.view.as_deref(),
                Some([mcf_syntax::ast::ViewNode::Element(e)]) if e.name.name == "Window")
        })
        .or(all.first())
        .map(|c| c.name.name.clone())
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: SAMEORIGIN\r\n\
Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn error_json(e: &mcf_runtime::RuntimeError) -> String {
    let d = &e.diagnostic;
    eprintln!("erreur[{}] {}: {}", d.code.id, d.code.name, d.message);
    json!({ "error": format!("{} : {}", d.code.id, d.message) }).to_string()
}

#[cfg(test)]
mod tests {
    use super::safe_relative;

    #[test]
    fn only_plain_source_paths_are_editable() {
        assert!(safe_relative("app.mcf").is_ok());
        assert!(safe_relative("ui/écran principal.uimcf").is_ok());
        assert!(safe_relative("reglages.cfg").is_ok());
        for bad in [
            "",
            "../x.mcf",
            "a/../../x.mcf",
            "/etc/x.mcf",
            "C:/x.mcf",
            ".cache.mcf",
            "a/.git/x.mcf",
            "x.rs",
            "x.mcf.exe",
            "x",
            "a\\..\\x.mcf",
            "x$.mcf",
        ] {
            assert!(safe_relative(bad).is_err(), "accepté à tort : {bad}");
        }
    }
}
