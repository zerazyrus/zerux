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
- Chưa phát hành (vẫn mang số 0.4.0), commit này chưa đẩy. Mac của anh còn chạy bản `b9dae03`; dữ liệu trước khi đổi app: `~/.zerux-backup-20261228-0937`.

## Next
1. Anh đồng ý thì thay app Mac bằng `dist/release/`, đẩy `main`, build bộ cài Windows (`gh workflow run release.yml -f publish=false`).
2. Anh đăng nhập Google thật trên Mac, PC, iPhone (`scripts/iphone.sh`, máy phải mở khoá); thử chat, terminal, 4G, gập Mac rồi mở lại.
3. Sửa theo kết quả thử rồi sang giai đoạn 2.

## Blockers / open questions
- Cần anh thử trên iPhone và PC Windows thật.
- Bản phát hành công khai có đóng sẵn địa chỉ máy chủ tài khoản hay không: chờ anh chọn.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
