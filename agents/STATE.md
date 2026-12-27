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
- [ ] Giai đoạn 4: nhiều máy tính trong một cửa sổ
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- Giai đoạn 1 đã commit tại chỗ, chưa đẩy, chưa phát hành. Server của anh đã cấu hình; `authorized_keys` ở đó đang trống, chờ khoá của Mac thật.
- Bản Zerux trong Applications còn là 0.4.0, chưa có tính năng này.

## Next
1. Anh đồng ý thì build (`scripts/release.sh local`) và thay app trong Applications; chép khoá từ Settings > Devices lên server; bật đường server riêng.
2. Cài app iPhone (`scripts/iphone.sh`, cần cáp và Developer Mode), ghép, thử trên 4G, tắt bật Wi-Fi của Mac.
3. Sửa theo kết quả thử rồi sang giai đoạn 2.
4. Khi có dịp: chạy thật Codex và Claude; thử bản Windows/Linux thật.

## Blockers / open questions
- Cần anh thử trên iPhone thật, và cho phép thay app đang chạy.
- Trước giai đoạn 3: anh chọn đường thông báo (xem `agents/DEVICES.md`).
- Chưa có tài khoản Codex/Claude để thử.
