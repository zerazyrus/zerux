# STATE - in-flight work
Updated: 2027-01-03 by omp (claude-opus), Mac

## Goal
Anh dùng Zerux làm app chính thay Codezera (PMS, git, SFTP: `agents/DAILY.md`; nhiều thiết bị: `agents/DEVICES.md`). Phần code đã xong và phát hành; giờ sửa theo góp ý khi anh dùng thật.

## Checklist
- [x] Phát hành 0.6.0 (`8b473f27`) cho Mac, Windows, Linux: PMS, `zerux pms`, Source Control, Git Graph, SFTP, OMP viết tiêu đề và commit, `zerux_project_*`, `zerux acp-mcp-call`
- [x] Phát hành 0.6.1 (`643a3954`) cho Mac, Windows, Linux: chuyển động 120 khung/giây trên Mac, sidebar vẽ mọi hàng. GitHub hết máy Mac ở bước `publish`, đã đóng gói và công bố từ Mac
- [x] Quy trình phát hành mới `scripts/release.sh publish` (`771a9621`): GitHub build Windows/Linux, Mac làm phần còn lại. `try` chạy trọn một lượt ở `b17f9cca` (20 phút 38 giây); bản cuối thêm tải song song và tải tiếp khi đứt mạng, mới thử từng phần
- [x] Công cụ dự án chạy đúng với OMP thật trên 0.6.0: liệt kê, đọc, thêm, đổi, xoá
- [x] Skill `~/.agents/skills/zerux-identity` (ngoài repo) dùng các công cụ đó, không cần ghép nối; đã thử với app thật, trừ bước `ckit harness init`
- [x] Workflow `release` còn một đường: chạy là công bố, không chạy test (`da0fb343`)
- [x] Logo OMP và tên máy trên iPhone (`ba992638`): kiểm kiểu và test web, iPhone, client-runtime qua hết
- [x] OMP gọi CloudGO AI Gateway qua VPN khi ở ngoài mạng công ty (`acp/cloudgo_vpn.rs`): đã thử với OMP và VPN thật; chưa thử ở mạng thật sự bị chặn
- [x] Giọng nói: server Rust, TinyASR, web, vỏ app, iPhone, bản dịch. Đã thử trọn bằng Chrome với file tiếng Việt và model thật; phần chưa thử ở `agents/KNOWLEDGE.md`
- [ ] Cài lại app iPhone để có phần trên
- Gác lại: thông báo đẩy (giai đoạn 3), tới khi anh có tài khoản Apple Developer trả phí. Không làm Web Push thay.
- Anh bỏ, không đề nghị lại: 0.5.2 (siết `zerux-connect`), `scripts/dev-app.sh`, nhập phiên cho agent OMP có sẵn.

## Current
- Đã phát hành 0.7.0 ngày 03/01/2027 bằng releasezera, chỉ cho macOS ARM và Windows x64; Mac Intel và Linux tạm dừng ở 0.6.2 (thêm lại trong `targets` của `release.toml`). Cả hai bộ cài mở được trên máy ảo sạch.
- Khoá ký bản cập nhật là khoá mới (mật khẩu khoá cũ đã mất): ai đang dùng 0.6.2 trở xuống phải tải và cài đè 0.7.0 một lần.
- 0.7.0 chưa thử thật: bấm micro và đọc câu trả lời thành tiếng trong bản đã ký, trên Mac lẫn Windows; kiểm kiểu giao diện web (`pnpm typecheck`) chưa chạy xong lần nào sau khi thêm phần đọc; đăng nhập OMP vào CloudGO AI Gateway trên PC thật còn thiếu git, Visual C++ Runtime, Bun.
- Hàng trống trong Settled chưa tái hiện được, bản sửa là theo nghi ngờ (`agents/KNOWLEDGE.md`, mục Vỏ app): nếu anh gặp lại trên 0.6.1 thì xem ngay lúc hàng còn trống.
- Mac của anh lần cuối ghi nhận chạy 0.6.0, cập nhật lên 0.6.1 trong app. PC lần cuối ghi nhận vẫn là bản thử mang số 0.4.0: cập nhật ngay trong app.
- Chưa thử thật: PMS với tài khoản thật (nhất là lưu các ô mới của ticket), SFTP với server thật, `zerux_project_clone` trong app, Import phiên OMP, logo và tên máy trên iPhone.
- Anh nói dùng giữa các thiết bị thấy ổn nhưng chưa nói rõ đã thử gì (Google thật, 4G, gõ tiếng Việt, khoá màn hình, PC và Mac tự thấy nhau).
- Có thể dọn khi anh đồng ý: `~/.zerux-backup-*` (6 bản, mới nhất `20261228-1833`), dữ liệu thử `~/Library/Application Support/net.thezera.zerux.dev`.

## Next
1. Trước 01/01/2027: anh cắm cáp iPhone, chạy `scripts/mobile.sh` để ký lại app (lặp lại mỗi 7 ngày), rồi mở một thread OMP xem đúng logo và có tên máy.
2. Anh dùng thử PMS và SFTP thật; sửa theo góp ý. Ngoài các việc anh yêu cầu thì giống mẫu gốc của giao diện là đủ.
3. Có thay đổi đáng ra bản mới: hỏi anh, rồi theo `RELEASING.md` (lệnh `publish` tự chạy test).

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
