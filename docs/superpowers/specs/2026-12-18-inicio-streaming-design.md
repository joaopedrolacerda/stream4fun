# Início no estilo de streaming — desenho curto

## Intenção
O app deve abrir direto nas recomendações, com cara de serviço de streaming: escolher o que
assistir primeiro; buscar e catálogos de addons ficam numa aba própria. Aprovado pelo usuário
em 2026-12-18 ("isso ai") sobre o esboço com destaque, "Continue assistindo" e rodapé.

## Objetivos
- Abas na ordem: **Início**, **Buscar**, **Minha lista**, **Addons**. O app (PC e TV) abre no Início.
- Início = destaque + prateleiras + rodapé:
  - **Destaque**: imagem de fundo larga, nome, tipo · ano · gêneros, descrição em até 3 linhas,
    botões **▶ Assistir** (abre a página do título, onde estão as fontes) e **+ Minha lista**.
    Título escolhido: primeiro item da primeira prateleira "Porque você…"; sem ela, o primeiro
    item da primeira prateleira que não seja "Continue assistindo". Sem item, o destaque some.
  - **Continue assistindo** (era "Assistidos recentemente"), com barra de progresso no pôster
    quando há ponto salvo (filme: pelo id; série: o episódio mais recente cujo id começa pelo id da série).
  - **Rodapé**: dica "Com base…", AniList e Limpar histórico, que hoje ficam no topo.
- **Buscar** = o que hoje é "Filmes & Busca", sem mudanças de comportamento.
- TV: navegação pelo controle cobre destaque → prateleiras → rodapé, e Voltar leva ao Início.

## Não objetivos
- Destaque que troca sozinho (complica o foco na TV; fica para depois).
- O problema de "segurar até carregar": aguarda o usuário dizer onde acontece.

## Abordagens
1. **Reaproveitar a aba de recomendações como Início (escolhida):** troca rótulos, ordem e aba
   inicial; mantém os ids `tab-recommendations`/`tab-movies`, dos quais o código da TV depende.
2. Criar uma aba nova "home" e apagar "Para você": mais limpo no nome, mas reescreve toda a
   navegação da TV sem ganho para o usuário.

## Decisões deixadas ao construtor
- Altura do destaque (PC ~46vh, TV ~42vh) e gradiente sobre a imagem.
