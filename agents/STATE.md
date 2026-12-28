# STATE - in-flight work
Updated: 2026-12-28 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.5.0 (Mac, Windows, Linux): đăng nhập Google, thiết bị, nhiều máy, app iPhone, soát bảo mật
- [ ] Phát hành 0.5.1: thanh tiêu đề Windows, build trên Mac và PC của anh
- [ ] 0.5.2: mục `zerux-connect` ở giai đoạn 5 của `agents/DEVICES.md` (đã đề nghị, chờ anh đồng ý)
- [ ] Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Giai đoạn 3: thông báo đẩy

## Current
- 0.5.1 bỏ thanh tiêu đề trên Windows, nút cửa sổ nằm trong header (`app/src/system/windows.{rs,js}`, `.wco` trong `index.css`). Đã kiểm biên dịch cho Windows và thử giao diện bằng Chrome; chưa chạy trên Windows thật (kéo, phóng to, đổi cỡ, đóng về khay).
- 0.5.0 đã công bố, `main` đã đẩy. Test server 391 qua hết trước khi phát hành.
- Mac của anh vẫn chạy bản thử `c35472dd` (mang số 0.4.0), PC cũng được chép bản thử đó: anh cập nhật lên 0.5.0 ngay trong app. Dữ liệu Mac trước khi đổi app: `~/.zerux-backup-20261228-1833`.
- iPhone: app `net.thezera.zerux.mobile` đã cài, bản thử đã gỡ. Chữ ký hết hạn 01/01/2027, sau đó cắm cáp chạy lại `scripts/mobile.sh`.
- Anh nói thử thấy ổn nhưng chưa nói rõ đã thử những gì (Google thật, 4G, gõ tiếng Việt, khoá màn hình, PC và Mac tự thấy nhau).
- Bản 0.5.0 dùng chung giao thức `zerux-connect` với dịch vụ đang chạy; không phải cập nhật server cho bản này.

## Next
1. Hỏi anh có làm 0.5.2 không. Nếu có, bắt đầu từ `crates/connect/src/lib.rs:291` (cách tính `label`) và `crates/server/src/account.rs:205` (dữ liệu gửi khi đăng nhập): thêm bí mật riêng của mỗi bản cài, không bao giờ trả nó trong danh sách máy. Sửa cả app iPhone nếu giao thức đổi.
2. `crates/tunnel/src/lib.rs`: `Handle::open` xin chỗ từ một semaphore dưới `MAX_STREAMS`, giữ tới khi luồng đóng; đầy thì từ chối luồng đó, không để đứt đường hầm. Thêm `limit_conn` vào nginx trong `docs/account-server.md`.
3. Giới hạn lượt `/signin` dở theo từng địa chỉ. Kiểm bằng `cargo test --workspace`, rồi hỏi anh trước khi cập nhật dịch vụ trên server: tên máy đổi nên có thể phải đăng nhập và ghép lại.
4. Sửa theo góp ý khi anh dùng thật, rồi sang giai đoạn 2.

## Blockers / open questions
- Chờ anh trả lời về 0.5.2, kể cả việc cập nhật server tài khoản.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
