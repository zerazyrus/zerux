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
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- Giai đoạn 1 và 4 đã đẩy lên `main` (`9a424ba`), chưa phát hành; Mac của anh đã chạy bản này, đường server riêng đã nối. Bộ cài Windows thử: run 52057876552, artifact `build-windows` (hết hạn 2026-12-30). Bản này vẫn mang số 0.4.0. Dữ liệu trước khi đổi app: `~/.zerux-backup-20261227`.

## Next
1. Anh cài bản thử trên PC Windows: Settings > Devices > Add a computer, dán link của Mac, duyệt ở Mac.
2. Cài app iPhone (`scripts/iphone.sh`, cần cáp và Developer Mode), ghép, thử trên 4G, tắt bật Wi-Fi của Mac.
3. Sửa theo kết quả thử rồi sang giai đoạn 2.
4. Khi có dịp: chạy thật Codex và Claude; thử bản Windows/Linux thật.

## Blockers / open questions
- Cần anh thử trên iPhone và PC Windows thật.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
