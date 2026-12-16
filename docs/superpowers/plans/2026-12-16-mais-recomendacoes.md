# Mais recomendações — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Prateleiras mais longas, mais prateleiras pessoais, prateleiras por gênero e de lançamentos, sem títulos repetidos.

**Architecture:** O core (`crates/core/src/recommend`) ganha prateleiras maiores e lançamentos no `ImdbSource`. O servidor (`crates/server/src/recommendations.rs`) passa a gerar sementes de gênero e remove títulos repetidos e já assistidos antes da checagem de addons.

**Tech Stack:** Rust, tokio, axum, serde; Cinemeta e AniList públicos.

**Spec:** `docs/superpowers/specs/2026-12-16-mais-recomendacoes-design.md`

## Global Constraints
- `SHELF_SIZE` = 30.
- `MAX_SEEDS` = 8, `SEEDS_PER_ORIGIN` = 4.
- No máximo 3 prateleiras de gênero.
- Títulos de prateleira em português: "Mais séries de {gênero}", "Mais filmes de {gênero}", "Lançamentos em séries", "Lançamentos em filmes".
- Só APIs públicas; uma fonte que falha só some, não derruba as outras.
- Commits só quando o usuário pedir (regra da sessão): os passos de commit ficam de fora.

## Review Focus
- Catálogo `year` do Cinemeta fora do ar → "Séries/Filmes populares" continuam aparecendo (Task 1 testa `recent_releases` puro; a busca de lançamentos usa fallback vazio, não `try_join!`).
- Começo de janeiro, ano atual quase vazio → completa com o ano anterior (Task 1).
- Histórico só com animes ou sem gêneros → nenhuma prateleira de gênero, sem erro (Task 2).
- Gênero sem tradução ("Game-Show") → aparece como veio (Task 2).
- Mesmo título em várias prateleiras → fica só na primeira; prateleira que esvazia some (Task 3).

---

### Task 1: Prateleiras mais longas e lançamentos no core

**Files:**
- Modify: `crates/core/src/recommend/mod.rs` (`SHELF_SIZE` 20 → 30)
- Modify: `crates/core/src/recommend/anilist.rs` (`recommendations(perPage: 25…)` → 40, para sobrar após filtrar adultos)
- Modify: `crates/core/src/addon/mod.rs` (`CatalogItem.release_info`)
- Modify: `crates/core/src/recommend/imdb.rs`
- Modify: struct literals de `CatalogItem` em `anilist.rs` e `crates/server/src/recommendations.rs` (`release_info: None`)

**Interfaces:**
- Produces: `CatalogItem.release_info: Option<String>` (`#[serde(default, rename = "releaseInfo", skip_serializing_if = "Option::is_none")]`).
- Produces: `fn year_of(unix_seconds: u64) -> i32` e `fn recent_releases(items: Vec<CatalogItem>, years: &[i32]) -> Vec<CatalogItem>` em `imdb.rs`.

- [ ] **Step 1: Testes em `imdb.rs`**
  - `year_of_converts_unix_time`: `year_of(0) == 1970`, `year_of(1_798_761_599) == 2026` (31/12/2026 23:59:59 UTC), `year_of(1_798_761_600) == 2027`.
  - `keeps_only_recent_releases_newest_year_first`: itens com `releaseInfo` "2025", "1993", "2026–", sem `releaseInfo`, "2026" → `recent_releases(.., &[2026, 2025])` devolve os nomes na ordem `["2026–", "2026", "2025"]` (ano mais novo primeiro, ordem original dentro do ano, sem duplicar id).
- [ ] **Step 2:** `cargo test -p stream4fun-core recommend::imdb` → falha (funções não existem).
- [ ] **Step 3:** Implementar. `year_of` pelo algoritmo civil-from-days (sem dependência nova). `popular()` passa a devolver, nesta ordem: "Séries populares", "Filmes populares", "Lançamentos em séries", "Lançamentos em filmes". Lançamentos buscam o catálogo `year` com `fetch_catalog_by_genre(base, tipo, "year", ano)` para o ano atual e o anterior; erro em qualquer uma dessas buscas vira lista vazia (não propaga). Resultado truncado em `SHELF_SIZE`.
- [ ] **Step 4:** `cargo test -p stream4fun-core` → tudo passa.

### Task 2: Mais sementes e sementes de gênero no servidor

**Files:**
- Modify: `crates/server/src/recommendations.rs`

**Interfaces:**
- Consumes: `Seed` (core), `ImdbSource::handles` aceita seed não-anime com gêneros.
- Produces: `fn genre_seeds(history: &[HistoryEntry]) -> Vec<Seed>`; `fn genre_label(genre: &str) -> String`.

- [ ] **Step 1: Testes**
  - `genre_shelves_follow_most_watched_genres`: histórico com séries Drama+Crime, série Drama, filme Sci-Fi, anime Action (is_anime) → headings `["Mais séries de drama", "Mais séries de crime", "Mais filmes de ficção científica"]`; cada seed tem `genres` com um só gênero e `media_type` certo; nenhuma vem do anime.
  - `untranslated_genre_keeps_its_name`: `genre_label("Game-Show") == "Game-Show"`, `genre_label("Sci-Fi") == "ficção científica"`.
  - Ajustar `played_titles_come_before_monitored_ones` se a ordem mudar com `SEEDS_PER_ORIGIN = 4` (esperado: igual).
- [ ] **Step 2:** `cargo test -p stream4fun-server recommendations` → falha.
- [ ] **Step 3:** Implementar. Contar pares (tipo, gênero) só de entradas não-anime com tipo `movie`/`series`; empate desempata por quem apareceu primeiro no histórico (mais recente). Tradução cobre os 19 gêneros do Cinemeta: Action ação, Adventure aventura, Animation animação, Biography biografia, Comedy comédia, Crime crime, Documentary documentário, Drama drama, Family família, Fantasy fantasia, History história, Horror terror, Mystery mistério, Romance romance, Sci-Fi ficção científica, Sport esporte, Thriller suspense, War guerra, Western faroeste. `seed.name` = `"genre:{tipo}:{gênero}"` (não colide com títulos). Em `list`, as sementes de gênero vão depois das pessoais na mesma chamada a `shelves`.
- [ ] **Step 4:** `cargo test -p stream4fun-server recommendations` → passa.

### Task 3: Sem repetidos nem já assistidos

**Files:**
- Modify: `crates/server/src/recommendations.rs`
- Test: `crates/server/tests/e2e_flow.rs`

**Interfaces:**
- Produces: `fn drop_repeats(shelves: &mut Vec<Shelf>, watched_ids: &HashSet<String>)`.

- [ ] **Step 1: Testes**
  - `each_title_shows_once_and_watched_ones_never`: prateleiras A=[x,y], B=[y,z], C=[w], assistidos={w} → A=[x,y], B=[z], C removida.
  - e2e `e2e_recommends_from_watch_history`: atualizar os títulos/índices esperados se a nova prateleira de gênero ou de lançamentos mudar a ordem; manter as checagens de "Porque você assistiu Mock Series" com `tt778`.
- [ ] **Step 2:** rodar → falha.
- [ ] **Step 3:** Implementar e chamar em `list` com as prateleiras próprias do AniList + sugeridas, antes de `openable`; `watched_ids` = `media_id` do histórico.
- [ ] **Step 4:** `cargo test --workspace` → tudo passa.

### Task 4: Verificação manual
- [ ] Rodar o servidor, abrir "Para você" e confirmar as novas prateleiras, até 30 cards por prateleira e nenhum título repetido.
