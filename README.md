# Atlas Storage

Application Windows pour analyser l’espace disque, repérer des doublons et comprendre ce qui occupe un volume. Les résultats peuvent être consultés, comparés à un relevé antérieur ou exportés.

## Fonctionnement

Le moteur Rust parcourt les volumes et conserve les observations dans un index SQLite local. L’interface React et Tauri 2 présente la répartition des tailles et l’inventaire d’applications. Les pistes de nettoyage restent à examiner. La quarantaine, la restauration et le nettoyage destructif sont désactivés dans cette version de production.

## Démarrage

Installer Node.js 22 ou 24, la version de Rust indiquée dans `rust-toolchain.toml`, les outils de compilation Visual C++ et WebView2. Lancer `npm ci`, puis `npm run desktop:dev` pour accéder aux volumes Windows. `npm run dev` lance l’interface seule.

`crates/atlas-core/` contient le moteur Rust, `src-tauri/` les commandes natives et `src/` l’interface. Pour les contrôles, utiliser `npm run test:unit` et `cargo test -p atlas-core --locked`. Les [limites de validation](docs/validation.md) couvrent notamment les dossiers inaccessibles et les analyses partielles.
