# fastsh (Vortex Arge sürümü)

Yapay zekâ ajanlarının Windows'ta komut çalıştırmasını, dosya aramasını ve dosya okumasını hızlandıran yerel bir araç. Ajana üç MCP aracı verir (`run`, `run_batch`, `session`); `rg`, `fd`, `cat`, `jq`, `awk` gibi sık kullanılan komutları yeni süreç açmadan kendi içinde çalıştırır ve uzun çıktıyı ajanın bağlamını doldurmayacak biçimde kısaltır.

[QwinkleTee/fastsh](https://github.com/QwinkleTee/fastsh) v1.4.3 sürümünden (MIT lisansı) ayrılmış şirket içi sürümdür. Asıl projeden farkları:

- **İnternete çıkmaz.** HTTP istemcisi, `fetch`, `websearch` ve güncelleme kodu çıkarıldı. Programın açtığı tek bağlantı kendi bilgisayarındaki `127.0.0.1` adresidir (istatistik paneli ve port yoklaması). Ajanın fastsh üzerinden çalıştırdığı `git`, `npm` gibi programlar kendi bağlantılarını kurmaya devam eder.
- **Güncelleme almaz, hazır exe indirmez.** Exe kurulum sırasında bu depodaki kaynak koddan bir kez derlenir ve hep aynı yerden çalışır.
- **Yalnız istenen projeye kurulur.** Kullanıcı düzeyindeki ajan ayarlarına dokunmaz, hook ya da kısayol kurmaz.

## Kurulum

Bu bölüm ajana yazılmıştır. Kullanıcı bu depoyu gösterip "bunu bu projeye kur" dediğinde aşağıdaki iki adımı sen çalıştır; kullanıcının elle yapacağı bir şey yoktur.

1. `C:\vortex\fastsh` klasörü yoksa depoyu oraya indir. Klasör varsa bu adımı atla; `git pull` çalıştırma. Klasör var ama içinde `install.ps1` yoksa başka bir oturum depoyu o anda indiriyordur; birkaç saniye bekleyip 2. adıma geç.

   ```
   git clone https://github.com/vortexarge/fastsh C:/vortex/fastsh
   ```

2. Kurulum betiğini çalıştır. `<PROJE>` yerine kullanıcının projesinin kök klasörünü, `<AJAN>` yerine kendi kimliğini yaz.

   ```
   powershell -NoProfile -ExecutionPolicy Bypass -File C:/vortex/fastsh/install.ps1 -Project "<PROJE>" -Agent <AJAN>
   ```

| Ajan | `<AJAN>` | Projeye yazılan dosyalar |
|---|---|---|
| Claude Code | `claude-code` | `.mcp.json`, `.claude/rules/fastsh.md`, `.claude/settings.local.json` |
| Cursor | `cursor` | `.cursor/mcp.json`, `.cursor/rules/fastsh.mdc` |
| VS Code (GitHub Copilot) | `vscode` | `.mcp.json`, `.github/instructions/fastsh.instructions.md` |
| Codex CLI | `codex` | `.codex/config.toml`, `AGENTS.md` içinde işaretli bölüm |
| Gemini CLI | `gemini-cli` | `.gemini/settings.json`, `GEMINI.md` içinde işaretli bölüm |
| Antigravity | `antigravity` | `.agents/mcp_config.json`, `.agents/rules/fastsh.md` |

Betik şunları yapar:

- Exe daha önce derlenmediyse kaynak koddan derler ve `C:\vortex\fastsh\bin\fastsh.exe` olarak bırakır. İlk derleme birkaç dakika sürer; aynı bilgisayardaki sonraki kurulumlar derleme yapmaz. Başka bir kurulum o anda derleme yapıyorsa bitmesini bekler ve onun exe'sini kullanır.
- Rust derleyicisi yoksa resmî kurucusuyla (rustup) kurar. Derleme için Visual Studio C++ Build Tools gerekir; yoksa `winget` ile kurmayı dener, bu adım yönetici onayı isteyebilir.
- Exe'yi projeye MCP sunucusu olarak kaydeder ve ajana fastsh kullanmasını söyleyen kural dosyasını yazar. Var olan ayar dosyalarına yalnız kendi kaydını ekler.

Betik bitince çıktısındaki `next:` satırını kullanıcıya ilet; çoğu ajanda oturumu yeniden başlatmak yeterlidir.

`.claude/settings.local.json` kişiye özeldir, Git'e eklenmez. `C:\` yazılamıyorsa depoyu başka bir klasöre indirip betiği oradan çalıştır; betik bulunduğu klasöre göre çalışır.

## Kaldırma

```
C:/vortex/fastsh/bin/fastsh.exe uninstall --project "<PROJE>"
```

Projeye yazılan kayıtları ve kural dosyalarını siler. Exe, `C:\vortex\fastsh` klasörü silinene kadar yerinde kalır.
