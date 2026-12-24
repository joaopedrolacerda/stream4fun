# Busca por gênero, mais recentes primeiro

**Objetivo:** achar novidades de um gênero na aba Buscar sem saber o nome do título.

## Comportamento

- Só gênero: mostra os títulos assim que o gênero é escolhido. Gênero e nome: resultados do nome
  que são daquele gênero; sem gênero informado, ficam de fora. Só nome: como antes.
- Ordem: data de lançamento, ou ano quando não há data; sem nenhum dos dois, no fim.
  O que ainda não estreou não aparece. Em séries vale a estreia.
- Gêneros em português, montados com o que os catálogos dos addons declaram.
- Falha de um addon é isolada.

## Abordagens

1. **Populares do gênero + lançamentos deste ano e do anterior (escolhida):** novidades ainda pouco
   populares e também títulos mais antigos.
2. Só reordenar os populares: mais simples, perde lançamentos pouco conhecidos.
3. Só os lançamentos do ano: poucos títulos por gênero.

## Limites

A lista traz os mais recentes entre os títulos consultados, não todos os do gênero.
Sem mudança no banco; a API só ganha o parâmetro opcional `genre` e a lista de gêneros.
