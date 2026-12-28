# STATE - in-flight work
Updated: 2026-12-28 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.5.0 (Mac, Windows, Linux): đăng nhập Google, thiết bị, nhiều máy, app iPhone, soát bảo mật
- [x] Phát hành 0.5.1: thanh tiêu đề Windows
- [ ] 0.5.2: mục `zerux-connect` ở giai đoạn 5 của `agents/DEVICES.md` (đã đề nghị, chờ anh đồng ý)
- [ ] Anh chuyển sang dùng Zerux hằng ngày: `scripts/dev-app.sh` và nhập phiên cho agent OMP có sẵn (đã đề nghị cả hai, chờ anh đồng ý)
- [ ] Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Giai đoạn 3: thông báo đẩy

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
1. Hỏi anh chọn việc nào trước: công cụ cho bản thử, nhập phiên OMP, hay 0.5.2. Chưa sửa code cho việc nào.
2. Công cụ cho bản thử: viết `scripts/dev-app.sh` gói lệnh build `Zerux Dev` (`git add -f`), rồi theo `app.config().identifier` tắt cập nhật (`app/src/updater.rs:157`, `enabled`) và tắt cài lệnh `zerux` (`launcher()` trong `app/src/cli.rs`). Kiểm: mở bản thử, Settings không cho cập nhật hay cài lệnh.
3. Nhập phiên OMP: cho `agent_of` và `import` (`crates/server/src/acp/manage.rs`) nhận driver `omp`, bỏ điều kiện `driver === "acpRegistry"` cho OMP ở `ui/apps/web/src/components/settings/ProviderInstanceDetail.tsx:731`, thêm nút nhập nhiều phiên. Kiểm bằng `cargo test -p zerux-server --test acp`.
4. 0.5.2, nếu anh đồng ý: bắt đầu từ `crates/connect/src/lib.rs:291` (cách tính `label`) và `crates/server/src/account.rs:205` (dữ liệu gửi khi đăng nhập): thêm bí mật riêng của mỗi bản cài, không bao giờ trả nó trong danh sách máy. Sửa cả app iPhone nếu giao thức đổi.
5. `crates/tunnel/src/lib.rs`: `Handle::open` xin chỗ từ một semaphore dưới `MAX_STREAMS`, giữ tới khi luồng đóng; đầy thì từ chối luồng đó, không để đứt đường hầm. Thêm `limit_conn` vào nginx trong `docs/account-server.md`.
6. Giới hạn lượt `/signin` dở theo từng địa chỉ. Kiểm bằng `cargo test --workspace`, rồi hỏi anh trước khi cập nhật dịch vụ trên server: tên máy đổi nên có thể phải đăng nhập và ghép lại.
7. Sửa theo góp ý khi anh dùng thật, rồi sang giai đoạn 2.

## Blockers / open questions
- Chờ anh trả lời về công cụ cho bản thử, nhập phiên OMP, và 0.5.2 (kể cả việc cập nhật server tài khoản).
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
