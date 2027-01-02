# Kiến thức thiết kế

Đọc khi sửa server, agent, terminal, git hoặc vỏ app. Đường dẫn không ghi gốc là trong `crates/server/src/`.

## Giao thức giao diện ↔ server
- WS `/ws?frameParts=1&ackWindow=4`, mỗi frame là một JSON kiểu Effect RPC (`rpc.rs`, `crates/protocol`).
- Chống tràn: tối đa 8 chunk chưa Ack; stream terminal thêm giới hạn 64 KB. Frame trên 48 KB được cắt phần. Rảnh 20 giây thì server gửi `Pong`.
- Struct Rust viết tay, không sinh từ schema (`typify` không đọc được). Test so mọi phản hồi với `rpc.json`, nên method mới phải có test gọi nó.
- Giao diện gửi lại lệnh cùng `commandId` khi mất phản hồi: server phải nhớ biên nhận và trả đúng kết quả cũ.
- `defaults.json` là mặc định của cài đặt và phím tắt; `settings.json`, `keybindings.json` chỉ lưu phần khác mặc định.

## Thiết bị khác (`auth.rs`, `remote.rs`, `own_server.rs`, `account.rs`)
- Server luôn chỉ nghe loopback; `tailscale serve` nhận HTTPS rồi chuyển vào. Không dùng cổng đang bật Funnel, không lấy cổng người dùng đang phục vụ thứ khác; cổng đã lấy ghi ở `remote-port` để lần mở sau bật lại và tắt đúng cổng.
- Bật/tắt chỉ từ vỏ app (lệnh Tauri `remote_set`), điện thoại không tự mở được. Mọi phiên có đủ quyền.
- Thiết bị ghép lưu trong bảng `device_sessions` dạng băm, gia hạn 30 ngày khi còn dùng. Phiên của cửa sổ trên máy chỉ ở bộ nhớ và không gỡ được, vì mỗi lần mở app có mã mới.
- Nhiều máy trong một cửa sổ: trang của Zerux máy khác có origin `http://127.0.0.1:<cổng>`, nên `Auth::admits` chỉ cho origin loopback vào, chỉ bằng token, vé hoặc link có chữ ký; cookie bị gỡ khỏi yêu cầu đó, trang internet luôn bị từ chối. Token mở socket bằng vé dùng một lần, sống 60 giây.
- Danh sách máy khác: `connections.rs` để token trong keyring của hệ điều hành, phần còn lại ở `connections.json`. Không khai `accessTokenRenewal`/`sessionKeyPairing`, nên giao diện dùng Bearer thường, không DPoP.
- `localhost` trong thread của máy khác không phải localhost máy này: vỏ macOS chặn (phân vùng có đuôi `|elsewhere`, `preview.rs`), và `enablePreviewTunnel` mặc định tắt vì server chưa có đường hầm.
- Cookie trên loopback mang số cổng trong tên (trình duyệt dùng chung cookie giữa các cổng); qua Tailscale tên cố định, để server đổi cổng thì điện thoại vẫn đăng nhập.
- Server riêng (`own_server.rs`): `ssh -R /run/zerux/<tên miền>.sock:127.0.0.1:<cổng>`, socket nằm trong thư mục chỉ nginx vào được. "Connected" đọc từ dòng `remote forward success` của `ssh -v`. Chết theo Zerux: Unix qua ống stdin của `sh` bọc ngoài, Windows qua job `KILL_ON_JOB_CLOSE`.
- sshd từ chối cả socket nếu `AllowTcpForwarding no` hay có `PermitListen`: phải để `AllowTcpForwarding remote` (triệu chứng: `port forwarding refused`).
- Ghép qua server riêng: `browser-session` giữ yêu cầu tối đa 50 giây chờ duyệt (iOS bỏ sau 60 giây). Số 4 chữ do thiết bị tự nghĩ, hiện ở hai màn hình, để người dùng trộm mã trước không được duyệt nhầm.
- Tài khoản Google (`account.rs`, `crates/connect` là dịch vụ, `crates/tunnel` là đường nối chung): máy giữ một WebSocket ra dịch vụ, tin nhắn JSON là chữ, mỗi yêu cầu là một luồng yamux ở dạng nhị phân. Mỗi máy có tên riêng `<16 số hex>.<tên miền>`, suy từ tài khoản và environment id nên đăng nhập lại vẫn thế.
- App iPhone đăng nhập bằng `ASWebAuthenticationSession`, dịch vụ trả về `zerux://account` khi `/signin` không có `port`; app không giữ đường hầm mà hỏi `GET /api/computers`. Mỗi lần thiết bị của tài khoản kết nối lại thì phiên cũ của nó bị bỏ (`Auth::admit`).
- Server trả `index.html` kèm `no-cache`, nếu không WebKit mở trang từ bộ nhớ khi máy tính đã tắt.
- App iPhone chạy trên Hermes: thiếu `toSorted`, `Intl.Segmenter`, `Intl.ListFormat`, và `formatToParts` tách "GMT+7" thành hai phần. Code trong `client-runtime`, `shared` cũng chạy ở đó. Ký bằng Apple ID miễn phí nên 7 ngày phải cài lại và không có thông báo đẩy.
- Thử đăng nhập tài khoản trên Simulator: chạy `zerux-connect` ở `http://localhost:<cổng>` với Google giả như `crates/server/tests/account.rs`; tên máy `<hex>.localhost` tự phân giải.
- App iPhone (`ui/apps/mobile`): thử bằng bản Debug trên Simulator + `expo start`; bấm và gõ bằng AXe (`axe tap --label`, `axe describe-ui`), không cần XCUITest. `expo prebuild` tạo lại `ios/` nên làm Metro tải lại app giữa chừng.
- App iPhone: `vp fmt` từng làm hỏng file `.inc` của Clang (lỗi `#endif without #if`); `.prettierignore` đã chặn, giữ nguyên các dòng đó.
- App iPhone: bundle id mới build với `generic/platform=iOS` ra hồ sơ ký thiếu máy (`0xe8008012`); phải build với `-destination id=<iPhone>`.
- Nối máy cùng tài khoản dùng lại đường ghép máy: dịch vụ xin máy kia một mã sống một phút, gắn với thiết bị của tài khoản (`account_device`). Máy kia có duyệt hay không là do `requireConnectDeviceApproval` của nó (mặc định tắt); thiết bị đã được tin (`trusted`) không hỏi lại. Gỡ khỏi tài khoản hoặc thu hồi thì phiên mất ngay.
- Giao diện tài khoản ở `ui/apps/web/src/connect/`: `ConnectComputersCoordinator` tự thêm máy và gỡ hết khi đăng xuất; máy người dùng đã gỡ nhớ ở `localStorage` (`zerux:connect-computers:v1`) để không tự thêm lại. Đăng nhập xong máy chưa công bố (`reachable: false`) cho tới khi người dùng bấm.
- Thử nhiều thiết bị phải cho mỗi thiết bị một lần đăng nhập riêng: hai trang dùng chung một thiết bị sẽ đá phiên của nhau (triệu chứng: "Still connecting", `/ws` trả 401).
- Mỗi đường vào từ xa (`Route` trong `auth.rs`) có một `CancellationToken`: tắt đường hoặc đổi tên máy thì cắt socket đã vào bằng đường đó (`way_closed`). Origin `http` của tên từ xa bị từ chối; mã ghép do thiết bị nào tạo thì mất cùng thiết bị đó khi thu hồi.
- Các yêu cầu trên một kết nối chạy song song; riêng `terminal.write` xếp hàng theo từng terminal (`rpc.rs`), nếu không gõ nhanh thì chữ bị đảo.
- Chứng chỉ từng tên máy lấy bằng HTTP-01, không dùng wildcard, vì wildcard cần API của nhà cung cấp DNS.
- Hàng đợi sự kiện của đường hầm không giới hạn: có giới hạn thì khi 20 yêu cầu cùng lúc nó giữ lại câu trả lời bên kia đang chờ, và đường nối rớt.
- Thử giao diện desktop bằng trình duyệt: có `desktopBridge` thì địa chỉ là dạng hash (`/#/settings/access`), và dữ liệu trống phải đặt `onboardingCompletedAt` trong `localStorage` trước.
- Tải thiếu một tệp giao diện thì trang tải lại; `chunkReloadGuard.ts` đợi server trả lời đã, nếu không điện thoại kẹt ở trang lỗi của nginx.
- `guard` chặn Host lạ và Origin khác Host. Ngoại lệ `/api/hooks/`, `/api/assets/` có mã bí mật trong đường dẫn; `/mcp` chỉ cho loopback.

## Thread
- Xoá thread là xoá hẳn: `checkpoints::deleted` đóng terminal và preview, bỏ ref, rồi `Threads::purge` chỉ để lại một dòng "Deleted thread" (`threads.purged = 1`). Thread phụ và subagent xoá theo. Thread nguồn giữ nội dung khi còn nhánh sống tách từ nó hoặc còn chờ gộp về; `finish_deletions` dọn nốt lúc khởi động. Phiên của CLI agent không bị đụng tới.
- SQLite: bảng sự kiện (mỗi sự kiện mang cả bản ghi sau khi đổi) + một projection JSON cho mỗi thread. Nối lại bằng `afterSequence`.
- Dừng thì giữ hàng đợi tới khi bấm tiếp tục. Tách/gộp nhánh kể lại lịch sử cho agent trong `<thread_context>`, 32 KB cuối (`handoff.rs`).

## Agent
- Codex: một tiến trình `codex app-server` dùng chung cho mọi thread, JSON-RPC qua stdio, mở lại bằng `thread/resume`, hoàn tác bằng `thread/revert`.
- Claude: nói stream-json thẳng với CLI `claude`, mỗi lượt một tiến trình (`--session-id`, rồi `--resume`), hoàn tác bằng `--resume-session-at`. Sau lần dùng cuối của ứng dụng MCP, tiến trình chỉ được giữ 5 phút.
- Antigravity: `agy acp`, mặc định tắt. `agy` ghi vào `$TMPDIR` không hỏi quyền, nên thử xin quyền phải dùng repo nằm ngoài đó. Agent ACP không chạy được ứng dụng MCP trong chat.
- Tài khoản Antigravity (`acp/accounts.rs`, `keyring.rs`): `agy` chỉ có một chỗ lưu đăng nhập cho cả máy, đổi tài khoản là ghi đăng nhập khác vào đó, lượt sau mới dùng. Tài khoản đang dùng luôn đọc từ chỗ lưu của `agy`, không nhớ riêng.
- OMP viết tiêu đề, tên nhánh, commit, báo cáo bằng `omp -p --output-schema` (`crates/server/src/text/cli.rs`), mặc định model `@smol`. Không dùng `--no-tools` hay `--no-extensions`: mất luôn model do extension nạp; công cụ bị chặn bằng `always-ask`, bộ nhớ tắt bằng `--config` phụ.
- `authenticate` của `agy` trả về ngay khi đang đăng nhập, nên thêm tài khoản phải chạy với `--gemini-dir` tạm và `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`. Lượt cũ còn chạy có thể ghi lại đăng nhập cũ: `settle` ghi lại tài khoản đã chọn. Chưa thử với hai tài khoản Google thật, keyring Linux và Windows.
- Test có Antigravity phải đặt `HOME`, `USERPROFILE` tạm và `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`, nếu không sẽ đọc Keychain thật.
- OMP: `omp acp`, mặc định tắt; phần riêng ở `acp/omp.rs`. Đăng nhập là `omp auth-broker login` trong terminal của Settings. OMP đổi model theo chế độ, nên luôn đặt chế độ trước rồi mới đặt model.
- CloudGO AI Gateway (`acp/cloudgo.rs`): hỏi key, thử key, chạy ckit cài đặt rồi nạp key vào OMP; có ckit thì nút Update chạy `ckit up` thay `omp update`. Địa chỉ gateway do người dùng nhập, không ghi vào repo. Quota đọc ở `/claude/v1/quota` bằng key lấy từ `omp auth export`, đọc lại sau mỗi lượt; `providerIds` giới hạn nó vào model của gateway.
- Gateway ngoài mạng công ty (`acp/cloudgo_vpn.rs`): khoá VPN `ss://` hỏi lúc đăng nhập gateway, để trong `providers/cloudgo-vpn-key`. OMP nhận proxy loopback chỉ dẫn tới gateway: đi thẳng trước, không được mới qua Shadowsocks tự viết, nhớ 5 phút theo mạng. `PI_PROXY_<nhà cung cấp>` chỉ lo phần hỏi model, nên thêm extension `cloudgo_vpn.ts` cho danh sách model và quota. OMP mở trong terminal không có phần này.
- Thử cài ckit với `HOME` tạm vẫn đụng Homebrew thật (`brew install gh`): để `/opt/homebrew/bin` trong PATH.
- ckit cần git. Máy chưa có: Windows tự tải và cài Git for Windows, rồi `process::learn_git` thêm vào `PATH` của Zerux đang chạy; Mac mở hộp cài Command Line Tools rồi chờ; Linux chỉ báo. Dòng cuối lệnh đăng nhập in ra thành thông báo lỗi, vì terminal đóng theo lượt đăng nhập. Phần Windows chưa chạy trên máy thật.
- `ckit.exe` cần Visual C++ Runtime x64: máy Windows mới không có thì mọi lệnh `ckit` thoát `-1073741515` mà không in gì. Lúc đăng nhập Zerux tự cài nó từ Microsoft, và cài Bun khi máy không có cả Bun lẫn npm (`ckit` cài codegraph bằng một trong hai). Trình cài Bun thay `PATH` của phiên đang chạy bằng riêng phần của người dùng, nên phải chạy trong tiến trình riêng. Sửa tận gốc là build `ckit.exe` với `+crt-static`, ở repo của ckit.
- Agent nhận công cụ của app qua máy chủ MCP `zerux` ở `/mcp`, mỗi thread một mã (`app_tools/`). Không có MCP gateway: agent tự đăng nhập máy chủ MCP của nó.
- Công cụ `zerux_project_*` (`app_tools/projects.rs`): đọc thì không hỏi, ghi chỉ chạy khi thread `full-access`, không ở Plan mode và đang có lượt chạy. Kiểm dữ liệu nằm ở đây vì `projects.mutate` tin giao diện đã kiểm. Xoá dự án đi chung một đường `projects::command` cho cả giao diện và agent.
- `projects.mutate` tự lưu `scripts`, model, chế độ worktree và auto pull vào `projectSettingsOverrides`: thread mới đọc ở đó, không đọc dòng dự án trong database.
- `zerux acp-mcp-call <tool> <json>` (`acp_mcp_call.rs`): agent ACP nhận biến `ZERUX_ACP_MCP_*` và `ZERUX_THREAD_ID` theo từng thread; `ZERUX_ACP_MCP_CLI` chỉ có khi `zerux-cli` nằm cạnh app. Lời hướng dẫn gửi sau tin nhắn đầu của phiên. Mã truy cập bị thay bằng `[redacted]` trong mọi thứ agent in ra; mã đổi mỗi lần Zerux khởi động.
- Test cần lệnh `zerux` thật nằm ở `app/tests/` (test của server không gọi được `zerux-cli`), dùng chung `crates/server/tests/common`.
- Giá trị bí mật để ngoài `settings.json`; khoá dán vào chat cất ra file riêng, agent chỉ nhận tên và đường dẫn (`secret_requests.rs`).

## File, terminal, git
- Tìm file và nội dung đi cây thư mục mỗi lần, không giữ chỉ mục trong RAM (repo 41-49 nghìn file: tên 80-95 ms, nội dung dưới 1 giây).
- Terminal giữ 1 MiB lịch sử. Lịch sử phải bỏ các câu hỏi (DA, DSR, OSC màu...) để phát lại không sinh câu trả lời (`terminal/history.rs`).
- Git đọc lại 3 giây một lần, chỉ khi có người xem. Checkpoint nằm ở ref ẩn `refs/zerux/checkpoints/<thread>/<lượt>/{start,end}`, dùng index riêng nên không đụng phần đang stage.
- Hoàn tác: agent trước, file sau; chỉ khôi phục file khi worktree là của riêng thread. PR/MR đi qua `gh`/`glab` trên máy.

## Giọng nói (`speech/`, `crates/speech`, `crates/tinyasr`)
- Model chạy trong tiến trình con: chính file chạy của app với tham số `__speech-worker` (`zerux_speech::run_if_asked` phải là lệnh đầu tiên của `main`). App không bao giờ giữ model trong RAM; hết giờ chờ thì tắt tiến trình con. Bỏ dở một yêu cầu chưa trả lời là giết tiến trình đó.
- Hai bộ nhận dạng: `transcribe-cpp` (file GGUF, Metal trên Mac, chỉ CPU trên Windows/Linux vì build ở đó chưa có Vulkan SDK) và TinyASR của Telegram (CPU, gói `.gz`, kèm ba file phụ `catalog::COMPANIONS`).
- `crates/tinyasr` là bản chép có ghi commit: bản trên crates.io cũ hơn và theo GPL. Cập nhật thì chép lại từ nguồn, `scripts/crate-licenses.py` lấy giấy phép của nó theo tên.
- Danh sách model là `speech/catalog.json`; thứ tự trong file là thứ tự hiện khi không có gợi ý. Thử không cần tải: file rỗng đúng cỡ kèm `.verified` (`tests/speech.rs`, `fake_speech.py`).
- Tải từ Hugging Face, kiểm SHA-256, đứt thì tải tiếp; `downloads_url` đổi được cả Hugging Face lẫn dịch vụ cloud sang máy giả.
- Giao diện mở `/ws/voice` bằng vé từ `/api/auth/websocket-ticket/media` ở mọi nơi, kể cả cửa sổ của chính máy này (phiên cookie cũng phải xin được vé).
- Lần đầu sau mỗi bản build, Metal biên dịch shader mất khoảng 5 giây nên Settings > Voice hiện chậm một lần.
- Apple Speech trên Mac là chương trình Swift riêng (`app/apple-speech`, `app/build.rs` biên dịch, cần Command Line Tools 26); `AppleSpeechEngine.swift` dùng chung với iPhone qua symlink. Tiếng Việt chạy bằng `DictationTranscriber`.
- Đọc thành tiếng: model chạy bằng thư viện audio.cpp tải về lúc cài model đầu tiên (`speech/voices.rs` ghim URL và SHA-256, không kèm trong app), eSpeak NG cũng vậy vì theo GPL. Trên Mac cần quyền `disable-library-validation` trong `app/Entitlements.plist` để nạp thư viện người khác ký.
- Danh sách giọng là `speech/voices.json`; model đầu và giọng đầu là mặc định. Tiếng Việt: `supertonic-3`.
- Một lượt đọc là một MP3 mã hoá ngay trong server (`speech/readings.rs`), phát trong lúc đang đọc; model tìm từ (`word-timing`) chạy ở tiến trình thứ hai. Dừng đọc là báo model ngừng, không giết tiến trình.
- Công thức: giao diện web tự đổi ra lời; server trả `null`, điện thoại đọc nguyên TeX.
- Windows: bộ nhận dạng viết bằng C++ cần `msvcp140.dll`, máy mới cài không có nên app không mở được. Bộ cài kèm DLL đó cạnh `zerux.exe` (`app/tauri.release.windows.conf.json`, `scripts/release-prepare.sh`); `releasezera try . windows-x64` bắt được loại lỗi này, `build` thì không.
- Thử micro trong Chrome: `--use-fake-device-for-media-stream --use-fake-ui-for-media-stream --use-file-for-fake-audio-capture=<wav>%noloop`.

## Cập nhật giao diện theo bản gốc
- `ui/` đang theo bản gốc 0.1.18. Lên bản sau: trộn ba chiều từng file (gốc cũ, gốc mới, `ui/`), đổi tên sản phẩm trong gốc trước khi trộn; đừng chép tay từng tính năng.
- Giữ nguyên bản của Zerux: `ConnectionsSettings.tsx`, `LabsSettingsPanel.tsx`, `AccessClientsSettings.tsx`, `AccessSettings.tsx`. Import theo `@zerux/contracts/<phần>`, không có file index chung.
- Sau khi trộn: `tsc --noUnusedLocals` để tìm code của tính năng đã bỏ, xuất lại giao thức, chạy `cargo test` (lược đồ mới có thể chặt hơn), chép bản dịch theo khoá câu, rồi tìm tên và địa chỉ của sản phẩm gốc còn sót.
- Trộn có thể làm mất một dòng cạnh phần đã bỏ mà không báo lỗi kiểu: test của gói là chỗ phát hiện.

## Windows và Linux
- Dừng agent và mọi thứ nó mở: Unix dùng process group, Windows dùng Job Object (`process::Group`). Không dò theo PID trên Windows: PID được dùng lại rất nhanh, và tiến trình con giữ số của cha đã tắt, nên sẽ dừng nhầm chương trình khác.
- Windows không có thanh tiêu đề (`dress` trong `system/windows.rs`): `windows.js` vẽ ba nút đè lên header và giả `navigator.windowControlsOverlay` để giao diện bật lớp `wco`, chừa chỗ. WebView2 tôn trọng `app-region`: thứ gì đè lên dải kéo mà cần bấm phải có `no-drag`. `window-state` không được lưu `DECORATIONS`, nếu không máy đã cài sẽ hiện lại thanh cũ. Linux giữ thanh của hệ thống.
- Windows: file vừa ghi có thể bị trình diệt virus giữ, xoá phải thử lại (`terminal::forget`). ConPTY hỏi vị trí con trỏ trước khi chạy, server tự trả lời (`process::after_first_question`). Terminal và script dự án chạy bằng PowerShell.
- Linux: AppImage đặt biến môi trường cho thư viện của nó; `process::own_variables` gỡ ra trước khi mở chương trình của người dùng. Build trên Ubuntu 22.04 để chạy được trên bản mới hơn.
- Mac Intel: máy arm64 link ra file x86_64 không có chữ ký sẵn, nên `scripts/release-prepare.sh` thêm `-adhoc_codesign`, thiếu thì Tauri không ký được app.
- Số bản chỉ nằm ở `Cargo.toml`: server lấy `CARGO_PKG_VERSION`, `vite.config.ts` đọc cùng chỗ. Không thêm `version` vào `ui/apps/web/package.json`, vì `releasezera version` không nâng file đó.
- Chưa có: trình duyệt trong app và nhập cookie (cả hai), lệnh `zerux` và kéo thư mục vào để thêm dự án (Windows). Bản cài Windows chưa có chữ ký.

## Vỏ app
- Chỉ trang của server trong app gọi được lệnh Tauri. Nút đóng chỉ ẩn cửa sổ, agent vẫn chạy.
- CPU khi để yên 0,5-0,7% một nhân nhờ `keep_caret_steady` (`app/src/main.rs`): WebKit vẽ con trỏ nhấp nháy theo từng khung hình, bỏ hàm này là lên lại 5,6%.
- WKWebView vẽ 60 khung/giây cả trên màn 120 Hz; `draw_at_display_rate` (`app/src/system/macos.rs`) tắt cờ riêng của WebKit để lên 120. CPU đo được không tăng.
- Hàng sidebar dùng lớp `skip-offscreen` (`index.css`), trên WebKit vẽ mọi hàng: có lần hàng vừa vào Settled bị trống hơn một phút, chưa tái hiện được, nghi `content-visibility`.
- Thử WebKit mà không hiện cửa sổ: WKWebView trong cửa sổ đặt ngoài màn hình, gọi `_setWindowOcclusionDetectionEnabled:` false, app `.prohibited`; vẫn vẽ đủ khung hình.
- Trình duyệt trong app gửi chuột/phím bằng script, nên trang chỉ nhận `isTrusted` không phản ứng.

## Đã làm
- Chat: hàng đợi, chen ngang, dừng, câu hỏi của agent, xin quyền, kế hoạch, ghim, tạm ẩn, nhóm, tách/gộp nhánh, tìm trong thread, file đính kèm, `/goal`, `/compact`, agent con.
- Agent: Codex, Claude, Antigravity, OMP và ACP Registry; đăng nhập, cài/cập nhật CLI, nhiều instance, hạn mức, tự chạy tiếp khi hết hạn mức hoặc sau khởi động lại, nhập phiên cũ.
- Dự án: worktree cho mỗi thread, dự án nhiều repo, clone, tạo mới, xem/sửa/tìm file, mở bằng trình sửa ngoài.
- Git: diff từng lượt, commit, push, mở PR/MR, hoàn tác. Terminal: chia đôi, giữ lịch sử.
- MCP: khai báo máy chủ, bật/tắt, ứng dụng trong chat, công cụ của app cho agent. Trình duyệt trong app, nhập cookie. Việc định kỳ và webhook.
- Dock hiện hai icon sau cập nhật: do `app.restart()` của Tauri mở bản mới khi bản cũ còn chạy, không phải do thay thư mục app. Phải đợi tiến trình cũ thoát rồi mới mở (`system::restart` ở `app/src/system/macos.rs`).
- Đang gõ mà ô chat mất bàn phím: trang trong tab trình duyệt (kể cả tab ẩn) gọi `focus()` thì WebKit chuyển bàn phím sang tab. Chặn bằng `_setShouldSuppressFirstResponderChanges:` (`app/src/preview.rs`), `agent.js` bù `focus`/`blur`. Dấu hiệu trong log WebKit: `pageProxyID=7` đổi trạng thái `31 to 29`.
- App: menu, thông báo, tự cập nhật (đã thử thật 0.2.0 lên 0.2.1), lệnh `zerux [thư mục]`, thống kê dùng, chẩn đoán, dọn dữ liệu.

## Chưa làm
- Giọng nói dùng card đồ hoạ trên Windows và Linux (cần Vulkan SDK lúc build).
- PMS và SFTP. Giảm RAM về mức đã chốt.
- Notarize, ký bản Windows; trình duyệt trong app cho Windows và Linux; bản Windows/Linux cho ARM.
- Lệnh terminal khác ngoài mở thư mục (tạo thread, quản lý dự án, chạy riêng server).
- Trình duyệt mặc định, theme bằng file, chính sách quản trị: chờ quyết.
- Nhỏ: theo dõi file thay đổi (hiện hỏi lại 3 giây một lần), tìm tên file có dấu lưu dạng tách dấu.

## Cố ý không làm
- Giọng nói: đọc chú thích trong tab trình duyệt, bộ lọc từ đệm tiếng Anh bằng mô hình ONNX (thay bằng danh sách từ ở `speech/fillers.rs`).
- Danh sách pull request/issue, cloud, MCP gateway, Review guides.
- Khối telemetry trong Diagnostics, prompt qua link web.

## Chưa thử thật
- Giọng nói: micro thật và hộp xin quyền trong app đã ký, iPhone, dịch vụ cloud với khoá thật, WebView2 và WebKitGTK (kể cả plugin âm thanh trong AppImage), clean up với agent thật.
- Tailscale thật và iPhone thật: mới thử bằng Tailscale giả, proxy HTTPS và Chrome khổ iPhone. App iPhone đã chạy trọn luồng đăng nhập trên Simulator (Google giả), chưa chạy trên máy thật. Gõ tiếng Việt, bàn phím, tai thỏ trên Safari thật chưa xem.
- Windows và Linux mới chạy trên máy GitHub (cài, mở app, chụp màn hình, test server). Chưa thử: khay hệ thống, bấm thông báo, Wayland, tự cập nhật, agent thật.
- Mac Intel mới chạy qua Rosetta.
- Một lượt chat với tài khoản Codex và Claude thật; mới chạy với CLI giả.
- Thông báo macOS sau khi người dùng bấm Allow.
- Tạo PR/MR thật từ app, nút "Revert files too", giữ ⌘Q bằng bàn phím thật, kéo thả file từ Finder.
