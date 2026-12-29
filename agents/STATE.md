# STATE - in-flight work
Updated: 2026-12-29 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.5.0 (Mac, Windows, Linux): đăng nhập Google, thiết bị, nhiều máy, app iPhone, soát bảo mật
- [x] Phát hành 0.5.1: thanh tiêu đề Windows
- [x] Giai đoạn 2: anh dùng thấy ổn (29/12/2026), chỉ sửa khi anh góp ý
- Gác lại (29/12/2026): giai đoạn 3, thông báo đẩy, tới khi anh có tài khoản Apple Developer trả phí. Không làm Web Push thay.
- Anh bỏ (29/12/2026): 0.5.2 (siết `zerux-connect`), `scripts/dev-app.sh`, nhập phiên cho agent OMP có sẵn. Không đề nghị lại.

## Current
- 0.5.1 đã công bố (`2b81820a`), `main` đã đẩy: Windows không còn thanh tiêu đề. Đã thử trên PC thật: kéo, bấm đúp, đổi cỡ cạnh trên, ba nút; chưa thử cập nhật từ bản cũ và kéo sát cạnh màn hình.
- Mac của anh vẫn chạy bản thử `c35472dd` (mang số 0.4.0), PC cũng được chép bản thử đó: anh cập nhật lên 0.5.1 ngay trong app. Dữ liệu Mac trước khi đổi app: `~/.zerux-backup-20261228-1833`.
- Anh sắp dùng Zerux làm app chính và phát triển tiếp trên nó; quy trình đã hướng dẫn: worktree riêng cho mỗi việc, build thành app `Zerux Dev` (lệnh trong `AGENTS.md`), không chép đè `Zerux.app`.
- Đã build và mở `Zerux Dev` cạnh Zerux đang chạy: khác cổng, khác database, tắt bản thử không ảnh hưởng bản chính. Chưa thử từng tính năng trong đó. Còn dữ liệu thử ở `~/Library/Application Support/net.thezera.zerux.dev`, xoá được.
- Nhập phiên OMP từ app khác: `omp acp` trả về đủ danh sách phiên của dự án này; chưa bấm Import trong Zerux.
- iPhone: app `net.thezera.zerux.mobile` đã cài, bản thử đã gỡ. Chữ ký hết hạn 01/01/2027, sau đó cắm cáp chạy lại `scripts/mobile.sh`.
- Anh nói thử thấy ổn nhưng chưa nói rõ đã thử những gì (Google thật, 4G, gõ tiếng Việt, khoá màn hình, PC và Mac tự thấy nhau).
- Bản 0.5.0 dùng chung giao thức `zerux-connect` với dịch vụ đang chạy; không phải cập nhật server cho bản này.

## Next
1. Không có việc đang chờ làm. Sửa theo góp ý khi anh dùng thật; giống mẫu gốc của giao diện là đủ, không tự đề xuất thêm phần mẫu gốc không có.
2. Trước 01/01/2027: anh cắm cáp iPhone, chạy `scripts/mobile.sh` để ký lại app (lặp lại mỗi 7 ngày).

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
