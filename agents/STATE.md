# STATE - in-flight work
Updated: 2026-12-29 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Anh dùng Zerux làm app chính thay Codezera (PMS, git, SFTP: `agents/DAILY.md`; nhiều thiết bị: `agents/DEVICES.md`). Phần code đã xong và phát hành; giờ sửa theo góp ý khi anh dùng thật.

## Checklist
- [x] Phát hành 0.6.0 (`8b473f27`) cho Mac, Windows, Linux: PMS, `zerux pms`, Source Control, Git Graph, SFTP, OMP viết tiêu đề và commit, `zerux_project_*`, `zerux acp-mcp-call`
- [x] Công cụ dự án chạy đúng với OMP thật trên 0.6.0: liệt kê, đọc, thêm, đổi, xoá
- [x] Skill `~/.agents/skills/zerux-identity` (ngoài repo) dùng các công cụ đó, không cần ghép nối; đã thử với app thật, trừ bước `ckit harness init`
- [x] Workflow `release` còn một đường: chạy là công bố, không chạy test (`da0fb343`)
- [x] Logo OMP và tên máy trên iPhone (`ba992638`): kiểm kiểu và test web, iPhone, client-runtime qua hết
- [ ] Cài lại app iPhone để có phần trên
- Gác lại: thông báo đẩy (giai đoạn 3), tới khi anh có tài khoản Apple Developer trả phí. Không làm Web Push thay.
- Anh bỏ, không đề nghị lại: 0.5.2 (siết `zerux-connect`), `scripts/dev-app.sh`, nhập phiên cho agent OMP có sẵn.

## Current
- Không có code dở. `main` trên máy và GitHub giống nhau tới `ba992638`. Sau 0.6.0 chỉ có thay đổi logo và iPhone, nằm ở mục Unreleased của `CHANGELOG.md`; chưa cần ra bản mới cho máy tính.
- Mac của anh chạy 0.6.0. PC lần cuối ghi nhận vẫn là bản thử mang số 0.4.0: cập nhật ngay trong app.
- Chưa thử thật: PMS với tài khoản thật (nhất là lưu các ô mới của ticket), SFTP với server thật, `zerux_project_clone` trong app, Import phiên OMP, logo và tên máy trên iPhone, workflow `release` bản rút gọn (lần phát hành tới là lần đầu chạy).
- Anh nói dùng giữa các thiết bị thấy ổn nhưng chưa nói rõ đã thử gì (Google thật, 4G, gõ tiếng Việt, khoá màn hình, PC và Mac tự thấy nhau).
- Có thể dọn khi anh đồng ý: `~/.zerux-backup-*` (6 bản, mới nhất `20261228-1833`), dữ liệu thử `~/Library/Application Support/net.thezera.zerux.dev`.

## Next
1. Trước 01/01/2027: anh cắm cáp iPhone, chạy `scripts/mobile.sh` để ký lại app (lặp lại mỗi 7 ngày), rồi mở một thread OMP xem đúng logo và có tên máy.
2. Anh dùng thử PMS và SFTP thật; sửa theo góp ý. Ngoài các việc anh yêu cầu thì giống mẫu gốc của giao diện là đủ.
3. Có thay đổi đáng ra bản mới: hỏi anh, chạy `cargo test --workspace`, rồi theo `RELEASING.md`.

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
