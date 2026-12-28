# STATE - in-flight work
Updated: 2026-12-28 by omp (claude-opus) on Zeras-MacBook-Pro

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
- Đã đẩy `main` tới `b9dae03`, chưa phát hành (vẫn mang số 0.4.0). Mac của anh chạy bản này; dữ liệu trước khi đổi app: `~/.zerux-backup-20261228-0937`.
- Bộ cài Windows thử: run 52210853902, artifact `build-windows`. Run báo hỏng chỉ vì GitHub không cấp máy macOS; test và build Windows, Linux đều qua.
- Google đã nhận redirect URI (gọi thử tới được trang đăng nhập). Chưa đăng nhập bằng tài khoản thật.

## Next
1. Anh đăng nhập ở Mac rồi ở PC, duyệt trên Mac, bấm Connect; thử chat, terminal, gập Mac rồi mở lại.
2. Cài app iPhone (`scripts/iphone.sh`), đăng nhập Google, duyệt trên Mac, thử trên 4G.
3. Sửa theo kết quả thử rồi sang giai đoạn 2.

## Blockers / open questions
- Cần anh thử trên iPhone và PC Windows thật.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
