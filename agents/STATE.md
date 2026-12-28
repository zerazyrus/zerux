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
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- Màn đăng nhập và thiết bị đã làm lại theo mẫu gốc: đăng nhập ở cuối thanh Settings, trang Environments và Sharing & access, máy cùng tài khoản tự nối, duyệt thiết bị mới là công tắc mặc định tắt. Đã đi hết luồng bằng hai server và một điện thoại giả với Google giả.
- Giao thức dịch vụ `zerux-connect` đổi theo: dịch vụ, app Mac, bộ cài Windows và app iPhone phải cùng bản này trở đi.
- Chưa phát hành (vẫn mang số 0.4.0). Mac của anh chạy `313682f`; dữ liệu trước khi đổi app: `~/.zerux-backup-20261228-1147`.
- Bộ cài Windows cùng bản: run 52226654872, artifact `build-windows`. Build Mac của run này hỏng vì GitHub không cấp được máy, không phải lỗi code.
- Đã so các trang còn lại với bản giao diện gốc mới hơn. Chờ anh chọn làm phần nào: phần chi tiết của trang Providers (Zerux đã có danh sách và chi tiết, bản mới sắp xếp lại; khác nhiều nhất), mở file trong hộp thoại, nút bỏ lọc dự án ở sidebar, xoá dự án ngay trong danh sách, tham số MCP theo từng dòng, áp một cài đặt cho mọi máy, các sửa lỗi giao diện nhỏ.

## Next
1. Cài app iPhone khi máy mở khoá (`scripts/iphone.sh`), cài bộ Windows mới trên PC.
2. Anh đăng nhập Google thật trên Mac, PC, iPhone; thử chat, terminal, 4G, gập Mac rồi mở lại.
3. Sửa theo kết quả thử rồi sang giai đoạn 2.

## Blockers / open questions
- Cần anh thử trên iPhone và PC Windows thật.
- Đã chốt: bản phát hành công khai không đóng sẵn địa chỉ máy chủ tài khoản, người dùng tự nhập.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
