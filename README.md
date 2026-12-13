# Stream4Fun

Cliente independente, compatível com o protocolo aberto de addons do Stremio, com catálogo,
recomendações, player com legendas e downloads. Não é um produto oficial do Stremio e não vem com
nenhum addon de streams.

## Homelab (Docker)

1. Copie esta pasta para o servidor (`target` e `data` não são necessários).
2. Crie o arquivo `.env` com a sua senha:

   ```sh
   cp .env.example .env
   nano .env
   ```

3. Construa e inicie. A primeira vez demora alguns minutos, porque compila o projeto:

   ```sh
   docker compose up -d --build
   ```

4. Abra `http://IP-DO-SERVIDOR:8765` e entre com a senha.
5. Para levar seus addons, use **Addons → Exportar addons** no computador atual e
   **Importar arquivo** no servidor.

| Tarefa | Comando |
|---|---|
| Ver o que está acontecendo | `docker compose logs -f` |
| Atualizar depois de copiar uma versão nova | `docker compose up -d --build` |
| Parar | `docker compose down` |

Addons, histórico e downloads ficam no volume `stream4fun-data` e sobrevivem às atualizações.
`docker compose down -v` apaga esse volume.

### Domínio próprio ou Tailscale

Por IP funciona direto. Para abrir por um nome, inclua-o em `STREAM4FUN_ALLOWED_HOSTS` no `.env`.
O proxy reverso precisa repassar o cabeçalho `Host` original e, com HTTPS, `X-Forwarded-Proto`.

Dentro de casa o acesso é por HTTP, sem criptografia. Não abra a porta 8765 para a internet: use uma
VPN, como o Tailscale, ou um proxy reverso com HTTPS.

## Windows, sem Docker

Coloque `stream4fun-server.exe` em uma pasta só dele, execute e abra <http://localhost:8765>.
Os dados ficam na subpasta `data`. Assim ele atende só o próprio computador e não pede senha.

Quando houver versão nova, o app avisa. Para atualizar, feche-o, troque o `.exe` pelo novo na mesma
pasta e abra de novo; a subpasta `data` continua valendo.

## Configuração

| Variável | Padrão | Para que serve |
|---|---|---|
| `STREAM4FUN_ADDR` | `127.0.0.1:8765` | Endereço e porta. `0.0.0.0:8765` abre para a rede e exige senha |
| `STREAM4FUN_PASSWORD` | sem senha | Senha de acesso, com 8 caracteres ou mais |
| `STREAM4FUN_ALLOWED_HOSTS` | vazio | Nomes pelos quais o app pode ser aberto, além de `localhost` e IPs |
| `STREAM4FUN_UPDATE_CHECK` | ligado | `off` desliga a consulta ao GitHub que avisa sobre versões novas |
| `STREAM4FUN_DATA_DIR` | `data` | Onde ficam o banco e os downloads |

## Desenvolvimento

```sh
cargo test
cargo run -p stream4fun-server
cargo build --release
```

As regras do projeto estão em [AGENT.md](AGENT.md).
