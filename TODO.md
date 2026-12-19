# À faire

État au 2026-12-19. Le langage est découplé de MCF Engine (D70) : ne rien modifier dans le moteur ni dans
`mcf_lang_bridge`. La suite de la phase 11 est la **cible web** (spec : [docs/cibles/web.md](docs/cibles/web.md)).

## Cible web (phase 11), dans l'ordre

1. ~~**Vues sans effets — MCF0716**~~ : fait le 2026-12-19 (`compiler/semantic/src/effects.rs`, D72 validée).
2. ~~**Crate WebAssembly**~~ : fait le 2026-12-19 (`compiler/web`, `mcf-web`). ABI dans `src/abi.rs`
   (tampons JSON, aucun import), test réel sous Node en CI (`tests/wasm_smoke.mjs`). Profondeur par défaut
   **500** : la pile native de V8 (~1 Mio) déborde vers 1 000 appels, avant la pile WebAssembly (8 Mio).
   `.wasm` release : 1,26 Mo (à réduire : `opt-level = "z"`, LTO). `loadConfig` et `main` pas encore
   gérés côté web (fichiers `.cfg` en mémoire : étape 4).
3. **`mcf.js`** : couche mince qui applique les changements au DOM (`textContent`, styles propriété par
   propriété), envoie clics et saisies, appelle `set_time(performance.now())` puis `tick` à chaque image.
4. **`mcf build --target web`** (D63–D65) : dossier statique `build/web/` (index.html, mcf.js, app.js,
   assets/, _headers), CSP stricte, empreintes SRI, seuls les fichiers cités par chemin littéral, MCF0717,
   MCF0718, MCF0719. Puis `mcf run --web` (ouverture en `file://`).
5. **Tests navigateur** (Playwright, Chromium et Firefox) en CI : affichage, clic, saisie, panneau d'erreur,
   refus en `http:`, aucune requête sortante.

## Atelier (`mcf studio`)

Fait le 2026-12-19 : onglets Aperçu / Code dans `mcf view --serve` (alias `mcf studio`), éditeur sans
dépendance (coloration, numéros de ligne, vérification pendant la frappe, erreurs soulignées, Ctrl+S qui
recharge l'aperçu, console des `print`). Suites possibles : complétion des noms, aller à la définition,
renommer un fichier, aperçu à côté du code (écran partagé), formatage (`mcf fmt`).

## Plus tard

- Pile par appel MCF élevée (~35 Kio en debug, ~6,8 Kio en release, mesure du 2026-12-11) : chercher à la
  réduire dans l'interpréteur.
- Programme web sérialisé « sans sources ni commentaires » (web.md §1) : choisir le format (AST sérialisé ou
  sources sans commentaires) avant l'étape 4.
- Valider D70 (cible web comme suite) et D71 (`LocalSession`) avec Aroun.
