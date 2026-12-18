# Séries do TVmaze e temporadas de anime — desenho curto

## Intenção
Mais sobre séries e animes no Início: o que saiu agora e o que está bem avaliado, além do
AniList. Aprovado pelo usuário em 2026-12-18 ("claro, pode fazer").

## Fontes testadas em 2026-12-18
- TVmaze: público, sem chave, traz nota, popularidade (`weight`) e código do IMDb. Usado.
- AniList: já usado; ganha temporadas. Kitsu: "em alta" parado. Jikan: fora do ar. TMDB: exige chave.

## Objetivos
- **Nova fonte TVmaze** (`RecommendationSource`, sem prateleiras pessoais):
  - "Novos episódios esta semana": séries com episódio exibido nos últimos 7 dias.
  - "Estreias de séries": séries cujo episódio S1E1 saiu nesses 7 dias.
  - Dados: `/schedule?country=US&date=D` e `/schedule/web?date=D` para cada um dos 7 dias
    (14 pedidos, abaixo do limite de 20 a cada 10 s do TVmaze), cache de 1 hora.
  - Filtros: código do IMDb obrigatório; idioma English, Portuguese, Japanese, Korean ou
    Spanish; fora os tipos News, Talk Show, Game Show, Sports, Variety, Award Show, Panel Show.
  - Ordem: `weight` (popularidade) e depois nota; uma série só uma vez.
  - Item: id IMDb, tipo series, pôster e descrição (sem HTML) do TVmaze.
  - Um dia que falha só fica de fora.
- **AniList**: "Animes no ar agora" vira "Temporada de {estação} {ano}"; novas "Melhores da
  temporada" e "Chegando {no/na} {estação} {ano}". Estações do AniList: inverno (jan–mar),
  primavera (abr–jun), verão (jul–set), outono (out–dez).
- Ordem das fontes: TVmaze, AniList, IMDb.

## Não objetivos
- Jikan como reserva; TMDB.

## Abordagens
1. **TVmaze como fonte própria (escolhida):** segue a trait existente, com falha e cache isolados.
2. Misturar o TVmaze no `ImdbSource`: menos arquivos, mas uma falha derruba as duas.
