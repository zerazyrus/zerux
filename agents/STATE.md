# STATE - in-flight work
Updated: 2026-12-25 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux trên nhiều thiết bị và điện thoại, qua Tailscale. Anh đã duyệt kế hoạch, dừng sau bước 2 để anh thử trên điện thoại.

## Checklist
- [x] Phát hành 0.4.0
- [x] 1. Đăng nhập an toàn: phiên lưu dạng băm, mã ghép một lần, chặn trang lạ, liệt kê và gỡ thiết bị
- [ ] 2. Điện thoại qua Tailscale: code xong (Settings > Devices, mã QR, app iPhone), chưa thử với Tailscale và iPhone thật
- [ ] 3. Chỉnh cho điện thoại (chat, bàn phím, diff, terminal), web app ở màn hình chính, thông báo đẩy
- [ ] 4. Nhiều máy tính: màn Environments, link ghép, sidebar gộp
- [ ] 5. Wi-Fi chung không cần Tailscale, máy SSH, chạy nền (khi cần)
- [ ] 6. App native đầy đủ chỉ khi bản web không đủ

## Current
- Code bước 1 và 2 đã commit tại chỗ, chưa đẩy, chưa phát hành. Máy anh chưa cài Tailscale.
- Tắt Zerux thì `tailscale serve` vẫn còn cấu hình: điện thoại thấy trang lỗi tới khi mở lại Zerux.

## Next
1. Anh cài Tailscale trên Mac và iPhone, bật MagicDNS và HTTPS Certificates; build app tại chỗ (`scripts/release.sh local`), bật trong Settings > Devices.
2. Cắm iPhone, chạy `scripts/iphone.sh`, quét mã, thử bằng 4G: chat, duyệt quyền, dừng agent. Sửa lỗi gặp phải rồi sang bước 3.
3. Khi có dịp: chạy thật Codex và Claude; thử bản Windows/Linux thật (khay hệ thống, thông báo, tự cập nhật, đổi tài khoản Antigravity).

## Blockers / open questions
- Chờ anh thử trên điện thoại.
- Chưa có tài khoản Codex/Claude để thử.
