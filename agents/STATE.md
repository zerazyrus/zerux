# STATE - in-flight work
Updated: 2026-12-28 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.4.0
- [x] Đăng nhập an toàn, danh sách thiết bị, Tailscale, app iPhone (`de34e58`)
- [ ] Giai đoạn 1: đường qua server riêng (code và server xong; chờ anh thử iPhone thật)
- [ ] Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Giai đoạn 3: thông báo đẩy
- [ ] Giai đoạn 4: nhiều máy tính trong một cửa sổ (code xong, làm trước 2 và 3 theo ý anh; chờ thử Windows thật)
- [ ] Đăng nhập Google để các máy tự thấy nhau (code xong cho máy tính và app iPhone, dịch vụ đã chạy trên server của anh; chờ thử với Google thật)
- [x] App iPhone viết riêng, 3 phần (xem `agents/DEVICES.md`); chờ anh thử trên iPhone thật
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- App iPhone (`ui/apps/mobile`) xong cả ba phần, đã rà trên Simulator với hai máy, agent giả và tài khoản qua Google giả; khung web cũ đã gỡ. Không có xem trước trình duyệt, thông báo đẩy, widget. Chưa thử trên iPhone thật.
- Sửa kèm: gõ nhanh trong terminal không còn đảo chữ (`rpc.rs`), phím số 3 trong terminal và phím tắt, thiết bị không tự báo chính nó là thiết bị mới.
- Màn đăng nhập và thiết bị đã làm lại theo mẫu gốc: đăng nhập ở cuối thanh Settings, trang Environments và Sharing & access, máy cùng tài khoản tự nối, duyệt thiết bị mới là công tắc mặc định tắt. Đã đi hết luồng bằng hai server và một điện thoại giả với Google giả.
- Giao thức dịch vụ `zerux-connect` đổi theo: dịch vụ, app Mac, bộ cài Windows và app iPhone phải cùng bản này trở đi.
- Chưa phát hành (vẫn mang số 0.4.0). `main` đã đẩy. Mac của anh chạy `c35472dd` (chương trình build trên GitHub, đóng gói và ký tại chỗ); dữ liệu trước khi đổi app: `~/.zerux-backup-20261228-1833`. Bộ cài Windows cùng bản: `~/Downloads/Zerux-windows-x64-setup-c35472dd.exe`. App iPhone đã build ở `target/mobile`, chưa cài; mở được đến 01/01/2027.
- Bộ cài Windows cùng bản: run 52226654872, artifact `build-windows`. Build Mac của run này hỏng vì GitHub không cấp được máy, không phải lỗi code.
- Đã trộn cả bản giao diện gốc mới hơn vào `ui/` (cách làm: `agents/KNOWLEDGE.md`), gồm 7 mục anh chọn: trang Providers, mở file trong hộp thoại, bỏ lọc dự án, xoá dự án trong danh sách, tham số MCP theo dòng, áp cài đặt cho mọi máy, các sửa lỗi nhỏ. Đã đẩy.

## Next
1. Nối và mở khoá iPhone, chạy `scripts/mobile.sh` (thay app khung web đang có trên máy), rồi gỡ bản thử `net.thezera.zerux.native` bằng `xcrun devicectl device uninstall app`.
1. Anh thử app iPhone trên máy thật: đăng nhập Google, 4G, chat, terminal; sửa theo góp ý.
2. Anh cài bộ cài Windows mới trên PC. Ổn thì hỏi anh số bản và phát hành theo `RELEASING.md`.
3. Anh đăng nhập Google thật trên Mac, PC, iPhone; thử chat, terminal, 4G, gập Mac rồi mở lại.
4. Sửa theo kết quả thử rồi sang giai đoạn 2.

## Blockers / open questions
- Cần anh thử trên iPhone và PC Windows thật.
- Đã chốt: bản phát hành công khai không đóng sẵn địa chỉ máy chủ tài khoản, người dùng tự nhập.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
