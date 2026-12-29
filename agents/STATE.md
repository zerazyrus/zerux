# STATE - in-flight work
Updated: 2026-12-29 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Đem việc hằng ngày ở Codezera (PMS, git, SFTP) sang Zerux: `agents/DAILY.md`. Trước đó: dùng Zerux giữa các thiết bị (`agents/DEVICES.md`), đã xong phần làm được.

## Checklist
- [x] Phát hành 0.5.0 (Mac, Windows, Linux): đăng nhập Google, thiết bị, nhiều máy, app iPhone, soát bảo mật
- [x] Phát hành 0.5.1: thanh tiêu đề Windows
- [x] Giai đoạn 2: anh dùng thấy ổn (29/12/2026), chỉ sửa khi anh góp ý
- [x] PMS, `zerux pms`, Source Control, Git Graph, SFTP (29/12/2026): code xong, đã đẩy `main`, chưa phát hành
- [x] Góp ý lần 1 của anh (29/12/2026): nút Tasks ở chân thanh trái, popup lớn, Changes mở Source Control, nhãn PMS tiếng Anh, giao diện theo phong cách Zerux
- [x] Góp ý lần 2 (29/12/2026): Settings > Integrations theo kiểu trang gốc, form ticket chia khung, sửa được gần hết các ô
- [x] Công cụ dự án `zerux_project_*` cho agent và `zerux acp-mcp-call` cho agent ACP (29/12/2026): code và test xong, đã đẩy `main`, chưa có trong bản đang cài
- [ ] Chuyển skill `~/.agents/skills/zerux-identity` sang gọi các công cụ đó, bỏ ghép nối và `zerux.mjs`: chỉ làm sau khi cài bản Zerux có hai phần trên
- Gác lại (29/12/2026): giai đoạn 3, thông báo đẩy, tới khi anh có tài khoản Apple Developer trả phí. Không làm Web Push thay.
- Anh bỏ (29/12/2026): 0.5.2 (siết `zerux-connect`), `scripts/dev-app.sh`, nhập phiên cho agent OMP có sẵn. Không đề nghị lại.

## Current
- Bản thử dựng trên GitHub từ `6c1ea365` (run 52454112868, vẫn mang số 0.5.1, chưa phát hành) nằm ở `dist/trial/6c1ea365/`: đủ Mac, Windows, Linux, đã ký. Có `zerux_project_*` và `acp-mcp-call`. Chờ anh cài đè lên Zerux; app cũ và mới cùng số bản, phân biệt bằng công cụ `zerux_project_list`.
- Bản thử có bốn phần mới: `target/release/bundle/macos/Zerux Dev.app`, chờ anh thử với tài khoản PMS và server thật. Em mới thử với PMS giả và sshd trên máy; lưu các ô mới của ticket chưa thử trên PMS thật.
- Sửa kèm: file trong worktree của thread trước đây không mở và không lưu được trong tab Files (`workspace::is_internal`, `Projects::folders`).
- 0.5.1 đã công bố (`2b81820a`), `main` đã đẩy: Windows không còn thanh tiêu đề. Đã thử trên PC thật: kéo, bấm đúp, đổi cỡ cạnh trên, ba nút; chưa thử cập nhật từ bản cũ và kéo sát cạnh màn hình.
- Mac của anh vẫn chạy bản thử `c35472dd` (mang số 0.4.0), PC cũng được chép bản thử đó: anh cập nhật lên 0.5.1 ngay trong app. Dữ liệu Mac trước khi đổi app: `~/.zerux-backup-20261228-1833`.
- Anh sắp dùng Zerux làm app chính và phát triển tiếp trên nó; quy trình đã hướng dẫn: worktree riêng cho mỗi việc, build thành app `Zerux Dev` (lệnh trong `AGENTS.md`), không chép đè `Zerux.app`.
- Đã build và mở `Zerux Dev` cạnh Zerux đang chạy: khác cổng, khác database, tắt bản thử không ảnh hưởng bản chính. Chưa thử từng tính năng trong đó. Còn dữ liệu thử ở `~/Library/Application Support/net.thezera.zerux.dev`, xoá được.
- Thanh trái: anh từng bật "Boring sidebar" (Settings > Labs) nên không có nhóm Working. Nhãn Done và chuyển động Working sang Done đã kiểm, giống mẫu gốc: thread đang mở thì hiện giờ, không hiện Done.
- Nhập phiên OMP từ app khác: `omp acp` trả về đủ danh sách phiên của dự án này; chưa bấm Import trong Zerux.
- iPhone: app `net.thezera.zerux.mobile` đã cài, bản thử đã gỡ. Chữ ký hết hạn 01/01/2027, sau đó cắm cáp chạy lại `scripts/mobile.sh`.
- Anh nói thử thấy ổn nhưng chưa nói rõ đã thử những gì (Google thật, 4G, gõ tiếng Việt, khoá màn hình, PC và Mac tự thấy nhau).
- Bản 0.5.0 dùng chung giao thức `zerux-connect` với dịch vụ đang chạy; không phải cập nhật server cho bản này.

## Next
1. Anh thử bản Zerux Dev; sửa theo góp ý, rồi hỏi anh trước khi phát hành.
2. Khi anh đã cài bản thử trên (thread có công cụ `zerux_project_list`), sửa skill `zerux-identity` theo mẫu skill identity cùng loại (`lib.sh`: `has_zerux`, `zerux_call`, `zerux_project_id`; `apply.sh`: in `NOT APPLIED` khi không có kết nối) và chạy thử script của nó.
3. Trước 01/01/2027: anh cắm cáp iPhone, chạy `scripts/mobile.sh` để ký lại app (lặp lại mỗi 7 ngày).
4. Còn lại: sửa theo góp ý; ngoài các việc anh yêu cầu thì giống mẫu gốc của giao diện là đủ.

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
