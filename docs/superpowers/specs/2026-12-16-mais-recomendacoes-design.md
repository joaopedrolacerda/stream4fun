# Mais recomendações na aba "Para você" — desenho curto

## Intenção
O usuário quer mais recomendações: prateleiras mais longas, prateleiras por gênero e lançamentos.
Hoje há no máximo ~9 prateleiras sugeridas de até 20 títulos.

## Objetivos
- Prateleiras com até 30 títulos (era 20).
- Até 8 prateleiras "Porque você assistiu/gostou de X" (era 4): até 4 do histórico recente e 4 favoritos do AniList, depois histórico antigo e lista monitorada.
- Até 3 prateleiras por gênero, a partir dos pares (tipo, gênero) mais frequentes no histórico de filmes/séries: "Mais séries de drama", "Mais filmes de ficção científica". Gêneros do Cinemeta traduzidos para português; gênero sem tradução aparece como veio.
- Prateleiras "Lançamentos em séries" e "Lançamentos em filmes", do catálogo `year` do Cinemeta (ano atual, depois o anterior), mantendo só títulos cujo `releaseInfo` começa por um desses anos.
- Cada título aparece uma vez só na aba, na primeira prateleira onde entrar; o que está em "Assistidos recentemente" não volta como sugestão.

## Não objetivos
- Prateleira de "mais bem avaliados" do IMDb: o catálogo `imdbRating` do Cinemeta traz uma ordem pouco útil (testado em 2026-12-16).
- Lançamentos de anime: "Animes no ar agora" já cobre.
- Fontes que pedem chave de API (TMDB, Trakt).

## Restrições
- Só APIs públicas, com cache e falha isolada (AGENT.md).
- A ordem atual de prateleiras se mantém: histórico, lista do AniList, pessoais, gênero, populares de cada fonte.

## Abordagens
1. **Gênero como semente (escolhida):** uma prateleira de gênero vira um `Seed` com um único gênero, que o `ImdbSource` já sabe atender pelo catálogo por gênero. Reaproveita cache, timeout e paralelismo.
2. Novo método `by_genre` na trait `RecommendationSource`: mais explícito, mas duplica o caminho de cache e obriga o AniList a implementar algo que não usa.
3. Gerar as prateleiras de gênero no servidor chamando o Cinemeta direto: fura a separação core/servidor.

Lançamentos entram em `ImdbSource::popular()`, depois de "Séries/Filmes populares". A remoção de repetidos fica no servidor (`recommendations::list`), antes da checagem de addons, para não checar títulos que serão descartados.

## Decisões deixadas ao construtor
- Nome exato da função que escolhe os gêneros e a tabela de tradução.
- `CatalogItem` ganha `release_info` opcional (`releaseInfo` no JSON).
