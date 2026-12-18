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

## Android TV

O app roda o motor Rust na TV e mantém o próprio perfil de addons. Você pode buscar títulos,
abrir catálogos, selecionar episódios e reproduzir fontes de vídeo direto com o controle remoto.
O app abre na mesma biblioteca visual do PC. Pressione **Voltar** na tela inicial para acessar
os catálogos em lista e o player nativo. Para levar seus addons,
exporte um backup no PC e importe em **Addons → Importar arquivo** na TV.

Para instalar pela rede, habilite a depuração sem fio, faça o pareamento e use
`adb install -r caminho/do/stream4fun-tv.apk`. [Conectar por ADB](https://developer.android.com/tools/adb#connect-to-a-device-over-wi-fi)

### Usar um servidor separado

Em **Outro servidor**, a TV também aceita um Stream4Fun já em execução na mesma rede. No Docker,
use o endereço que abre em outro dispositivo da casa. Se usar o executável no Windows, feche a
instância anterior e execute na pasta do executável, no PowerShell.

   ```powershell
   $env:STREAM4FUN_ADDR = '0.0.0.0:8765'
   $stream4funSecret = Read-Host 'Crie uma senha com pelo menos 8 caracteres' -AsSecureString
   $env:STREAM4FUN_PASSWORD = [pscredential]::new('stream4fun', $stream4funSecret).GetNetworkCredential().Password
   .\stream4fun-server.exe
   ```

Se o Windows perguntar, permita o acesso na rede privada. Digite na TV o IPv4 do PC
(consulte `ipconfig`) seguido de `:8765` e a senha que você escolheu.

### Compilar no Windows

Use JDK 17, Android SDK 35, NDK 28.1.13356709, Gradle 8.11.1 e uma instalação Rust com o compilador
do Windows no PATH. Com `ANDROID_HOME` apontando para o SDK, rode na raiz do projeto.

```powershell
rustup target add armv7-linux-androideabi aarch64-linux-android
.\android-tv\build-engine.ps1
gradle -p android-tv :app:assembleDebug
```

Use `-Abi armeabi-v7a` ou `-Abi arm64-v8a` no script para compilar só uma arquitetura.
O APK de teste fica em `android-tv/app/build/outputs/apk/debug/app-debug.apk`.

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
