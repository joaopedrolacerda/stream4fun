# AGENT.md — Regras e Diretrizes do Projeto

Este documento define as regras arquiteturais, técnicas e legais que devem ser seguidas por qualquer agente ou desenvolvedor que trabalhar neste aplicativo.

---

## 1. Visão Geral do Produto

Aplicativo leve de mídia rodando no PC (**Rust**) com interface desktop/web de baixo consumo de RAM (**Tauri v2**), capaz de:
1. Consumir **addons no protocolo aberto padrão Stremio** (HTTP + JSON).
2. **Transmitir mídia para a TV** via **DLNA/UPnP** e através de um **app cliente nativo para Android TV**.
3. **Monitorar filmes e séries** (watchlist estilo Radarr/Sonarr) e **gerenciar downloads** usando os próprios addons configurados pelo usuário.

---

## 2. Regras Legais, de Conteúdo e Marca

- **Zero conteúdo de streams pré-configurado:** O aplicativo **não** pode vir com addons de terceiros de streams/torrents pré-instalados, listas de streams ou URLs hardcoded de fontes de mídia protegida por direitos autorais.
- **Catálogo base de metadados (Cinemeta):** É permitido inicializar o **Cinemeta** (`https://v3-cinemeta.strem.io/manifest.json`) como fonte padrão de catálogos, pôsteres, sinopses e busca, pois ele fornece apenas metadados (zero streams/torrents).
- **Controle exclusivo do usuário:** Toda URL de addon de streams/legendas deve ser adicionada manualmente pelo usuário (ou importada da sua própria conta).
- **Descoberta de addons:** A seção "Descobrir" só lista o que os addons já instalados publicam via recurso `addon_catalog` do protocolo (ex.: Cinemeta). Nenhuma lista de addons pode ser embutida no código, e instalar exige sempre uma ação explícita do usuário.
- **Identidade própria:** Não utilizar o nome, logotipo ou identidade visual da marca "Stremio" como se fosse um produto oficial. Sempre deixar claro que se trata de um cliente independente compatível com o protocolo aberto de addons.
- **Licenças:** Respeitar rigorosamente as licenças open-source das bibliotecas utilizadas (MIT, Apache-2.0, etc.) e manter atribuições quando exigido.

---

## 3. Princípios de Arquitetura e Performance

- **Core centralizado em Rust (`axum` + `tokio` + `sqlite`):**
  - Toda a lógica de negócio (addons, monitoramento, fila de downloads, servidor de mídia local e DLNA) deve residir no Core em Rust.
  - As interfaces Desktop/Web e Android TV consomem a mesma API do Core. A TV também pode hospedar o mesmo servidor Rust dentro do próprio processo.
- **Baixo consumo de RAM e CPU:**
  - Não usar Electron ou embutir Chromium completo. Utilizar Tauri v2 (WebView nativa do sistema).
  - Usar I/O assíncrono e streaming em chunks; **nunca** carregar arquivos de vídeo inteiros em memória.
- **Persistência confiável:**
  - Addons instalados, watchlist, regras de monitoramento, progresso e histórico de downloads devem ser persistidos em **SQLite** para sobreviver a reinicializações.

---

## 4. Regras do Motor de Addons (Protocolo Stremio)

- Suportar o contrato HTTP/JSON padrão:
  - `manifest.json`
  - `/catalog/{type}/{id}.json` (com suporte a `extra` como `search`, `genre`, `skip`)
  - `/meta/{type}/{id}.json`
  - `/stream/{type}/{id}.json`
  - `/subtitles/{type}/{id}.json`
- **Isolamento de falhas:** Cada requisição a um addon deve ter *timeout* configurado e tratamento de erro isolado. Um addon lento ou fora do ar **nunca** pode travar os demais addons ou a interface.
- **Sanitização:** Validar esquemas JSON e URLs retornadas por addons externos antes de exibir, baixar ou transmitir.

---

## 5. Regras de Monitoramento e Downloads

- **Abstração por Provider (`DownloadEngine` trait):**
  - **HTTP / HLS:** download direto via HTTP com suporte a retomada (`Range`) e conversão/remux via `ffmpeg` quando necessário para `.m3u8`.
  - **Torrent / Magnet embutido:** via engine leve em Rust (ex.: `librqbit`), com suporte a download sequencial para reprodução imediata.
  - **Gerenciadores externos:** integração opcional via API com **qBittorrent (WebUI)** e **Aria2 (JSON-RPC)**.
- **Monitoramento (Watchlist):**
  - Executar verificações periódicas em background com intervalo configurável (evitar polling agressivo nos servidores dos addons).
  - Aplicar filtros definidos pelo usuário (resolução desejada, idioma, preferência por link direto vs. torrent).
  - Garantir **deduplicação**: nunca baixar novamente um filme ou episódio já concluído ou já presente na fila ativa.

---

### Recomendações e histórico

- Cada serviço de recomendação implementa a *trait* `RecommendationSource` (hoje: AniList para animes, catálogo IMDb/Cinemeta por gênero para filmes e séries). Só usar APIs públicas, com cache e falha isolada.
- O histórico do que foi assistido fica **apenas no SQLite local**, pode ser apagado pelo usuário e nunca é enviado inteiro: os serviços recebem só o nome ou o gênero do título usado como base.

---

## 6. Regras de Transmissão para TV

- **DLNA / UPnP:**
  - Descoberta automática de dispositivos na rede local via SSDP.
  - Controle via `AVTransport` (`SetAVTransportURI`, `Play`, `Pause`, `Stop`, `Seek`).
  - O servidor HTTP local do Core deve suportar `Range` requests (`206 Partial Content`) e cabeçalhos `Content-Type` / DLNA corretos para compatibilidade com Smart TVs (LG, Samsung, etc.).
- **App Android TV:**
  - Desenvolvido em **Kotlin + Jetpack Compose for TV + Media3 (ExoPlayer)**.
  - Usa o mesmo Core Rust em loopback por padrão, com um banco SQLite no armazenamento privado do app e autenticação interna por sessão. Pode acessar um Core externo pela rede local.
  - A interface da TV reutiliza os endpoints HTTP do servidor para addons, monitoramento e reprodução.

---

## 7. Segurança e Rede Local

- Por padrão, o servidor local deve escutar apenas em `127.0.0.1`.
- A API só aceita a própria página do app e programas locais: pedidos de outros sites abertos no navegador e nomes de domínio apontados para esta máquina são recusados (`guard.rs`). Não habilitar CORS permissivo.
- Para abrir na rede (`STREAM4FUN_ADDR`), a senha (`STREAM4FUN_PASSWORD`) é obrigatória: sem ela o servidor se recusa a iniciar. Acesso por IP é aceito; nomes de domínio precisam estar em `STREAM4FUN_ALLOWED_HOSTS`.
- A exposição na rede local (`0.0.0.0` / LAN) para uso do **Android TV** e **DLNA** deve ser explícita/configurável e contar com mecanismo simples de pareamento ou token para evitar acesso não autorizado na rede.

---

## 8. Padrões de Código e Qualidade (Clean Code, OCP e DRY)

- **Clean Code:**
  - Funções pequenas, coesas e de responsabilidade única, com nomes claros e semântica explícita.
  - Evitar aninhamento profundo de blocos (preferir *early returns* e fluxo linear).
  - Comentar apenas o **porquê** de decisões técnicas ou restrições não óbvias, nunca o **o quê** o código já diz.
  - **Rust:** Proibido usar `.unwrap()` ou `.expect()` em caminhos de produção/rede; tratar erros de forma explícita (`Result`, `thiserror`/`anyhow`).
- **Princípio Aberto/Fechado (OCP — Open/Closed):**
  - Módulos centrais devem ser **abertos para extensão e fechados para modificação** usando *traits* e composição:
    - **Downloads:** novos provedores (HTTP/HLS, Torrent, qBittorrent, Aria2, etc.) devem ser adicionados implementando a *trait* `DownloadEngine`, sem alterar o orquestrador da fila.
    - **Transmissão para TV:** novos alvos/protocolos (DLNA, Android TV, futuros protocolos) devem implementar uma *trait* comum (ex.: `MediaTarget`), sem reescrever o controlador de reprodução.
    - **Regras de Monitoramento:** filtros de qualidade, idioma e prioridade de fonte devem funcionar como regras plugáveis/compostas, evitando cadeias rígidas de `if/else`.
- **DRY (Don't Repeat Yourself):**
  - Não duplicar lógica de requisição HTTP, *timeout*, *retry*, validação de URL ou parsing JSON dos addons — centralizar em um cliente/camada única.
  - Manter modelos/contratos compartilhados (DTOs de protocolo de addons, estado da fila, respostas de API) em um único módulo/crate do Core, evitando redefinições paralelas.
  - Parametrizar comportamentos semelhantes em helpers reutilizáveis em vez de copiar e colar blocos parecidos.
- **Testes (Unitários e E2E):**
  - Manter testes unitários para: parsing de `manifest.json`/respostas de addons, motor de filtros/deduplicação do monitoramento e transições de estado da fila de downloads.
  - Manter **testes End-to-End (E2E)** validando o fluxo completo de ponta a ponta (ex.: servidor de addon mock -> Core API -> catálogo/metadados/streams -> monitoramento da watchlist -> fila/motor de download -> servidor de mídia local e envio DLNA/TV mockado), garantindo que todas as funcionalidades integradas operem corretamente após mudanças.
- **Documentação:**
  - Atualizar este `AGENT.md` sempre que uma decisão arquitetural importante for alterada ou adicionada.

---

## 9. Regras de Fluxo e Tomada de Decisão

- **Sempre perguntar antes de mudanças drásticas:**
  - Antes de executar qualquer alteração estrutural grande — como trocar bibliotecas principais, alterar o esquema do banco de dados de forma incompatível, mudar contratos da API local, remover módulos/funcionalidades ou reescrever fluxos centrais — o agente **deve parar, explicar o impacto e pedir confirmação ao usuário** antes de implementar.
- **Verificação completa antes de concluir:**
  - Nenhuma funcionalidade é considerada pronta sem passar nos testes unitários e nos testes E2E correspondentes ao fluxo implementado.
