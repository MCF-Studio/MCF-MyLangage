# À faire

État au 2026-12-11. Le langage est découplé de MCF Engine (D70) : ne rien modifier dans le moteur ni dans
`mcf_lang_bridge`. La suite de la phase 11 est la **cible web** (spec : [docs/cibles/web.md](docs/cibles/web.md)).

## Cible web (phase 11), dans l'ordre

1. **Vues sans effets — MCF0716** (D62, engagement D56). Dans `mcf-semantic` : refuser dans une expression
   d'un `.uimcf` l'appel d'une fonction qui affecte une globale, modifie une valeur non fraîche, ou utilise
   `emit`, `start`, `await`, `sleep`, `on … =>`, `cancel()`, `stop()`, `print`, `loadConfig`. Message avec la
   chaîne d'appels jusqu'à l'effet. Exemples valides et invalides dans `tests/conformance`.
2. **Crate WebAssembly** (`compiler/web`, `cdylib`, cible `wasm32-unknown-unknown`) : exporte une
   `LocalSession` (D71) avec une ABI à la main (pointeur + longueur, JSON des changements de vue). Aucune
   dépendance tierce (pas de wasm-bindgen). Taille de pile au lien : ~7 Mio pour 1 000 appels
   (`-C link-arg=-zstack-size=…`) ; `max_depth` en accord.
3. **`mcf.js`** : couche mince qui applique les changements au DOM (`textContent`, styles propriété par
   propriété), envoie clics et saisies, appelle `set_time(performance.now())` puis `tick` à chaque image.
4. **`mcf build --target web`** (D63–D65) : dossier statique `build/web/` (index.html, mcf.js, app.js,
   assets/, _headers), CSP stricte, empreintes SRI, seuls les fichiers cités par chemin littéral, MCF0717,
   MCF0718, MCF0719. Puis `mcf run --web` (ouverture en `file://`).
5. **Tests navigateur** (Playwright, Chromium et Firefox) en CI : affichage, clic, saisie, panneau d'erreur,
   refus en `http:`, aucune requête sortante.

## Plus tard

- Pile par appel MCF élevée (~35 Kio en debug, ~6,8 Kio en release, mesure du 2026-12-11) : chercher à la
  réduire dans l'interpréteur.
- Programme web sérialisé « sans sources ni commentaires » (web.md §1) : choisir le format (AST sérialisé ou
  sources sans commentaires) avant l'étape 4.
- Valider D70 (cible web comme suite) et D71 (`LocalSession`) avec Aroun.
