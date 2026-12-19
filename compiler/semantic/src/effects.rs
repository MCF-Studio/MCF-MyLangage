//! Vues sans effets (D62, engagement D56) : MCF0716. Spec : `docs/cibles/web.md` §5.
//!
//! Pendant la vérification des corps, chaque fonction ou méthode MCF reçoit un résumé : son
//! premier effet direct (affectation d'une globale, modification d'une valeur qui n'est pas
//! fraîche, `emit`, `start`, `await`, `sleep`, `on … =>`, `cancel()`, `stop()`, `print`,
//! `loadConfig`) et les fonctions MCF qu'elle appelle. Les `.uimcf` sont vérifiés après tous
//! les corps : un appel depuis une vue cherche alors, de proche en proche, une chaîne d'appels
//! jusqu'à un effet. Dans le doute, le compilateur considère qu'il y a un effet.
//!
//! Valeur **fraîche** : locale déclarée dans la fonction, qui n'a jamais reçu autre chose
//! qu'un littéral (structure, tableau, valeurs simples) ou un `duplicate(…)`. La modifier ne
//! change rien hors de l'appel. Un paramètre, `self`, une variable de `foreach` ne sont
//! jamais frais (valeurs partagées, D30).

use std::collections::{HashMap, HashSet};

use mcf_diagnostics::{codes, Diagnostic, Span};
use mcf_syntax::ast::*;

use crate::ui::expr_path;
use crate::{path_text, root_name, Analyzer, Builtin, FuncId, Resolved, Sym, Ty, MUTATING_METHODS};

/// Résumé des effets d'une fonction ou méthode MCF.
#[derive(Default)]
pub(crate) struct FuncEffects {
    /// Nom affiché (`formater`, `Joueur.renommer`).
    pub(crate) name: String,
    /// Premier effet direct : (description, fichier, endroit).
    pub(crate) direct: Option<(String, usize, Span)>,
    /// Fonctions MCF appelées : (fonction, fichier, endroit de l'appel).
    pub(crate) calls: Vec<(FuncId, usize, Span)>,
}

/// Prochaine étape vers un effet, une fois le graphe d'appels complet.
#[derive(Clone)]
enum Next {
    Direct(String, usize, Span),
    Call(FuncId, usize, Span),
}

/// État de l'analyse des effets, porté par l'analyseur.
#[derive(Default)]
pub(crate) struct EffectState {
    pub(crate) funcs: HashMap<FuncId, FuncEffects>,
    /// Locales fraîches de la fonction en cours.
    fresh: HashSet<String>,
    /// Locales qui reçoivent quelque part une valeur qui n'est pas fraîche (tout le corps,
    /// pour tenir compte des boucles).
    tainted: HashSet<String>,
    /// Expressions d'un `.uimcf` hors actions : les effets y sont refusés.
    pub(crate) in_view: bool,
    /// Calculé à la première vérification d'une vue, quand tous les corps sont connus.
    next: Option<HashMap<FuncId, Next>>,
}

impl Analyzer {
    /// Début du corps d'une fonction : `name` est le nom affiché dans les chaînes d'appels.
    pub(crate) fn effects_enter(&mut self, name: String, body: &Block) {
        let id = self.current_func.expect("fonction en cours");
        self.effects.funcs.entry(id).or_default().name = name;
        self.effects.fresh.clear();
        self.effects.tainted.clear();
        let mut tainted = HashSet::new();
        taint_block(body, &mut tainted);
        self.effects.tainted = tainted;
    }

    pub(crate) fn effects_leave(&mut self) {
        self.effects.fresh.clear();
        self.effects.tainted.clear();
    }

    /// Déclaration d'une locale : fraîche si sa valeur initiale l'est.
    /// `init_ty` : type de la valeur initiale.
    pub(crate) fn effects_local(&mut self, v: &VarDecl, init_ty: Option<&Ty>, table: usize) {
        if self.current_func.is_none() {
            return;
        }
        let name = &v.name.name;
        let fresh = !self.effects.tainted.contains(name)
            && v.init.as_ref().map_or(true, |e| {
                init_ty.is_some_and(|t| self.fresh_typed(e, t, table))
            });
        if fresh {
            self.effects.fresh.insert(name.clone());
        } else {
            self.effects.fresh.remove(name);
        }
    }

    /// Effets d'un appel déjà résolu (`res`).
    /// `args` : chaque argument avec son type.
    pub(crate) fn call_effects(
        &mut self,
        callee: &Expr,
        args: &[(&Expr, Ty)],
        res: &Resolved,
        table: usize,
    ) {
        match res {
            Resolved::Sym(Sym::Func { origin, .. }) => {
                let name = expr_path(callee).map_or_else(|| "?".to_string(), |p| path_text(&p));
                self.effect_call(*origin, &name, callee.span);
            }
            Resolved::Method {
                origin: Some(origin),
                ..
            } => {
                let name = match self.effects.funcs.get(origin) {
                    Some(f) if !f.name.is_empty() => f.name.clone(),
                    _ => match &callee.kind {
                        ExprKind::Member { field, .. } => field.name.clone(),
                        _ => "?".to_string(),
                    },
                };
                self.effect_call(*origin, &name, callee.span);
            }
            Resolved::Method { origin: None, .. } => {
                let ExprKind::Member { object, field } = &callee.kind else {
                    return;
                };
                let m = field.name.as_str();
                if MUTATING_METHODS.contains(&m) {
                    self.effect_mutation(object, &format!("`.{m}()`"), callee.span, table);
                    self.effects_store(object, args, table);
                } else if matches!(m, "cancel" | "stop") {
                    self.effect(format!("`.{m}()`"), callee.span);
                }
            }
            Resolved::Sym(Sym::Builtin(b)) => match b {
                Builtin::Print => self.effect("`print`", callee.span),
                Builtin::Sleep => self.effect("`sleep`", callee.span),
                Builtin::LoadConfig => self.effect("`loadConfig`", callee.span),
                Builtin::Duplicate => {}
            },
            _ => {}
        }
    }

    /// Une valeur qui n'est pas fraîche rangée dans une locale fraîche (`_l.push(x)`,
    /// `_l[0] = x`) la rend partagée à son tour.
    pub(crate) fn effects_store(&mut self, target: &Expr, values: &[(&Expr, Ty)], table: usize) {
        if self.current_func.is_none() {
            return;
        }
        let Some(n) = root_name(target) else { return };
        let shares = values.iter().any(|(v, ty)| !self.fresh_typed(v, ty, table));
        if shares && self.effects.fresh.contains(n) {
            self.effects.fresh.remove(n);
        }
    }

    /// `start`, `await`, `on … =>` : dans un `.uimcf`, déjà refusés comme logique (MCF0715).
    pub(crate) fn effect_logic(&mut self, what: &str, span: Span) {
        if self.current_func.is_some() {
            self.effect(what, span);
        }
    }

    /// Effet direct : noté pour la fonction en cours, refusé dans une vue.
    pub(crate) fn effect(&mut self, what: impl Into<String>, span: Span) {
        let what = what.into();
        if let Some(id) = self.current_func {
            let file = self.file;
            let f = self.effects.funcs.entry(id).or_default();
            if f.direct.is_none() {
                f.direct = Some((what, file, span));
            }
        } else if self.effects.in_view {
            self.report(
                Diagnostic::new(
                    &codes::UI_VIEW_SIDE_EFFECT,
                    span,
                    format!("{what} : un effet de bord, refusé dans une vue"),
                )
                .suggestion(SUGGESTION),
            );
        }
    }

    /// Appel d'une fonction ou méthode MCF.
    pub(crate) fn effect_call(&mut self, target: FuncId, name: &str, span: Span) {
        if let Some(id) = self.current_func {
            let file = self.file;
            self.effects
                .funcs
                .entry(id)
                .or_default()
                .calls
                .push((target, file, span));
        } else if self.effects.in_view {
            let Some(chain) = self.effect_chain(target) else {
                return;
            };
            let mut steps = vec![name.to_string()];
            steps.extend(chain);
            self.report(
                Diagnostic::new(
                    &codes::UI_VIEW_SIDE_EFFECT,
                    span,
                    format!(
                        "`{name}` a un effet de bord et ne peut pas être appelée depuis une vue"
                    ),
                )
                .note(steps.join(" → "))
                .suggestion(SUGGESTION),
            );
        }
    }

    /// Modification de la valeur désignée par `target` (champ, élément, `push`…).
    pub(crate) fn effect_mutation(&mut self, target: &Expr, what: &str, span: Span, table: usize) {
        if self.current_func.is_none() && !self.effects.in_view {
            return;
        }
        let description = match root_name(target) {
            Some(n) => match self.lookup(n, table) {
                Some(Resolved::Local) if self.effects.fresh.contains(n) => return,
                Some(Resolved::Local) => {
                    format!("{what} modifie `{n}`, une valeur partagée (paramètre, `foreach`, ou reçue d'ailleurs)")
                }
                Some(Resolved::Sym(Sym::Global { .. })) => {
                    format!("{what} modifie la variable globale `{n}`")
                }
                _ => format!("{what} modifie `{n}`"),
            },
            None if matches!(strip(target).kind, ExprKind::SelfRef) || self_root(target) => {
                format!("{what} modifie `self`")
            }
            None => format!("{what} modifie une valeur partagée"),
        };
        self.effect(description, span);
    }

    /// `x = …` : une globale est un effet ; une locale qui n'est pas fraîche le devient.
    pub(crate) fn effect_assign(
        &mut self,
        target: &Expr,
        value: &Expr,
        value_ty: &Ty,
        span: Span,
        table: usize,
    ) {
        if let ExprKind::Name { ident } = &strip(target).kind {
            match self.lookup(&ident.name, table) {
                Some(Resolved::Sym(Sym::Global { .. })) => self.effect(
                    format!("l'affectation de la variable globale `{}`", ident.name),
                    span,
                ),
                Some(Resolved::Local)
                    if self.current_func.is_some() && !self.fresh_typed(value, value_ty, table) =>
                {
                    self.effects.fresh.remove(&ident.name);
                }
                _ => {}
            }
        } else {
            self.effect_mutation(target, "l'affectation", span, table);
            self.effects_store(target, &[(value, value_ty.clone())], table);
        }
    }

    /// Valeur de type `ty` neuve, ou simple (copiée : la ranger ne partage rien).
    fn fresh_typed(&self, e: &Expr, ty: &Ty, table: usize) -> bool {
        is_simple(ty) || self.fresh_value(e, table)
    }

    /// Valeur neuve, que personne d'autre ne peut voir.
    fn fresh_value(&self, e: &Expr, table: usize) -> bool {
        match &e.kind {
            ExprKind::Int { .. }
            | ExprKind::Float { .. }
            | ExprKind::Str { .. }
            | ExprKind::Bool { .. }
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Is { .. } => true,
            ExprKind::Paren { expr } => self.fresh_value(expr, table),
            ExprKind::Array { items } => items.iter().all(|i| self.fresh_value(i, table)),
            ExprKind::StructLit { fields, .. } => {
                fields.iter().all(|f| self.fresh_value(&f.value, table))
            }
            ExprKind::Call { callee, .. } => matches!(&callee.kind, ExprKind::Name { ident }
                if matches!(self.lookup(&ident.name, table),
                    Some(Resolved::Sym(Sym::Builtin(Builtin::Duplicate))))),
            // Une valeur simple est copiée : la ranger ne partage rien.
            ExprKind::Name { ident } => self
                .lookup_typed(&ident.name, table)
                .is_some_and(|(_, ty)| is_simple(&ty)),
            // Variante d'énumération : `Couleur.Rouge`.
            ExprKind::Member { object, .. } => expr_path(object)
                .and_then(|p| self.resolve_path(&p, table))
                .is_some_and(|s| matches!(s, Sym::Enum { .. })),
            _ => false,
        }
    }

    /// Chaîne d'appels de `target` jusqu'à un effet : `formater (scores.mcf:12)`, …, `print
    /// (scores.mcf:18)`. `None` : aucun effet.
    fn effect_chain(&mut self, target: FuncId) -> Option<Vec<String>> {
        if self.effects.next.is_none() {
            self.effects.next = Some(self.effect_graph());
        }
        let next = self.effects.next.as_ref().expect("calculé");
        let mut steps = Vec::new();
        let mut cur = target;
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(cur) {
                return Some(steps); // impossible par construction ; par prudence
            }
            match next.get(&cur)? {
                Next::Direct(what, file, span) => {
                    steps.push(format!("{what}{}", self.where_(*file, *span)));
                    return Some(steps);
                }
                Next::Call(f, file, span) => {
                    let name = self.effects.funcs.get(f).map_or("?", |e| e.name.as_str());
                    steps.push(format!("{name}{}", self.where_(*file, *span)));
                    cur = *f;
                }
            }
        }
    }

    /// Pour chaque fonction qui a un effet, l'étape suivante vers cet effet. Les fonctions
    /// qui ont un effet direct d'abord, puis celles qui en appellent une, jusqu'à stabilité :
    /// la chaîne trouvée est la plus courte et ne boucle jamais.
    fn effect_graph(&self) -> HashMap<FuncId, Next> {
        let mut next: HashMap<FuncId, Next> = HashMap::new();
        for (id, f) in &self.effects.funcs {
            if let Some((what, file, span)) = &f.direct {
                next.insert(*id, Next::Direct(what.clone(), *file, *span));
            }
        }
        loop {
            let mut added = Vec::new();
            for (id, f) in &self.effects.funcs {
                if next.contains_key(id) {
                    continue;
                }
                if let Some((callee, file, span)) =
                    f.calls.iter().find(|(c, _, _)| next.contains_key(c))
                {
                    added.push((*id, Next::Call(*callee, *file, *span)));
                }
            }
            if added.is_empty() {
                return next;
            }
            next.extend(added);
        }
    }

    /// ` (fichier.mcf:12)` quand les sources sont connues.
    fn where_(&self, file: usize, span: Span) -> String {
        match self.sources.get(file) {
            Some(s) => format!(" ({}:{})", s.name, s.location(span.start).line),
            None => String::new(),
        }
    }
}

const SUGGESTION: &str =
    "faire le calcul dans une fonction sans effet, ou le déclencher par une action (onClick: …)";

fn strip(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren { expr } => strip(expr),
        _ => e,
    }
}

fn self_root(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::SelfRef => true,
        ExprKind::Member { object, .. } | ExprKind::Index { object, .. } => self_root(object),
        ExprKind::Paren { expr } => self_root(expr),
        _ => false,
    }
}

fn is_simple(ty: &Ty) -> bool {
    match ty {
        Ty::Bool
        | Ty::Int
        | Ty::Float
        | Ty::String
        | Ty::Char
        | Ty::Byte
        | Ty::DateTime
        | Ty::Enum { .. } => true,
        Ty::Dual(a, b) => is_simple(a) && is_simple(b),
        _ => false,
    }
}

/// Locales qui reçoivent quelque part une valeur qui n'est pas visiblement fraîche (sans
/// regarder les types), et variables de `foreach`.
fn taint_block(b: &Block, out: &mut HashSet<String>) {
    for s in &b.stmts {
        taint_stmt(s, out);
    }
}

fn taint_stmt(s: &Stmt, out: &mut HashSet<String>) {
    match s {
        Stmt::Assign { target, value, .. } => {
            if let ExprKind::Name { ident } = &strip(target).kind {
                if !obviously_fresh(value) {
                    out.insert(ident.name.clone());
                }
            }
        }
        Stmt::If(i) => {
            let mut cur = Some(i);
            while let Some(i) = cur {
                taint_block(&i.then_block, out);
                cur = match &i.else_branch {
                    Some(Else::Block(b)) => {
                        taint_block(b, out);
                        None
                    }
                    Some(Else::If(n)) => Some(n),
                    None => None,
                };
            }
        }
        Stmt::While { body, .. } => taint_block(body, out),
        Stmt::For { step, body, .. } => {
            taint_stmt(step, out);
            taint_block(body, out);
        }
        Stmt::Foreach { binding, body, .. } => {
            out.insert(binding.name.clone());
            taint_block(body, out);
        }
        _ => {}
    }
}

fn obviously_fresh(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int { .. }
        | ExprKind::Float { .. }
        | ExprKind::Str { .. }
        | ExprKind::Bool { .. }
        | ExprKind::Unary { .. }
        | ExprKind::Binary { .. }
        | ExprKind::Is { .. } => true,
        ExprKind::Paren { expr } => obviously_fresh(expr),
        ExprKind::Array { items } => items.iter().all(obviously_fresh),
        ExprKind::StructLit { fields, .. } => fields.iter().all(|f| obviously_fresh(&f.value)),
        ExprKind::Call { callee, .. } => {
            matches!(&callee.kind, ExprKind::Name { ident } if ident.name == "duplicate")
        }
        _ => false,
    }
}
