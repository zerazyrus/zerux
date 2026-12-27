# STATE - in-flight work
Updated: 2026-12-27 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.4.0
- [x] Đăng nhập an toàn, Settings > Devices, Tailscale, app iPhone (`de34e58`)
- [ ] Giai đoạn 1: đường qua server riêng (code và server xong; chờ anh thử iPhone thật)
- [ ] Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Giai đoạn 3: thông báo đẩy
- [ ] Giai đoạn 4: nhiều máy tính trong một cửa sổ (code xong, làm trước 2 và 3 theo ý anh; chờ thử Windows thật)
- [ ] Đăng nhập Google để các máy tự thấy nhau (code xong cho máy tính và app iPhone, dịch vụ đã chạy trên server của anh; chờ thử với Google thật)
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- Giai đoạn 1 và 4 đã đẩy lên `main` (`9a424ba`), chưa phát hành; Mac của anh đã chạy bản này, đường server riêng đã nối. Bộ cài Windows thử: run 52057876552, artifact `build-windows` (hết hạn 2026-12-30). Bản này vẫn mang số 0.4.0. Dữ liệu trước khi đổi app: `~/.zerux-backup-20261227`.
- Đăng nhập Google: commit trên `main` chưa đẩy. Đã kiểm trên server thật bằng máy tạm (chứng chỉ, HTTPS, mã ghép), đồ thử đã xoá. App iPhone đã chạy trọn luồng trên Simulator với Google giả. App Mac mới build ở `dist/release/`, chưa thay vào Applications.

## Next
1. Anh thêm redirect URI `https://<tên miền dịch vụ>/signin/google` vào OAuth client trong Google console.
2. Hỏi anh rồi thay app trên Mac; đẩy `main` và chạy `release` với `publish=false` để có bộ cài Windows mới.
3. Anh đăng nhập ở Mac rồi ở PC, duyệt trên Mac, bấm Connect; thử chat, terminal, gập Mac rồi mở lại.
4. Cài app iPhone (`scripts/iphone.sh`), đăng nhập Google, duyệt trên Mac, thử trên 4G.
5. Sửa theo kết quả thử rồi sang giai đoạn 2.

## Blockers / open questions
- Đăng nhập Google chờ anh thêm redirect URI.
- Cần anh thử trên iPhone và PC Windows thật.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
