# STATE - in-flight work
Updated: 2026-12-27 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Dùng Zerux giữa các thiết bị. Kế hoạch đầy đủ và danh sách việc: `agents/DEVICES.md`.

## Checklist
- [x] Phát hành 0.4.0
- [x] Đăng nhập an toàn, Settings > Devices, Tailscale, app iPhone (`de34e58`)
- [ ] Giai đoạn 1: đường qua server riêng
- [ ] Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Giai đoạn 3: thông báo đẩy
- [ ] Giai đoạn 4: nhiều máy tính trong một cửa sổ
- [ ] Giai đoạn 5: chạy ổn lâu dài, phát hành

## Current
- `de34e58` đã commit tại chỗ, chưa đẩy, chưa phát hành. Tailscale và iPhone thật chưa thử.
- Đã xem server của anh ở chế độ chỉ đọc: đủ sức, tên miền con đã trỏ về, chưa đổi gì trên đó.

## Next
1. Khi anh duyệt kế hoạch: làm giai đoạn 1, bắt đầu từ `remote.rs` và `auth.rs` (nhiều tên miền), rồi cấu hình server.
2. Khi có dịp: chạy thật Codex và Claude; thử bản Windows/Linux thật.

## Blockers / open questions
- Chờ anh duyệt kế hoạch và cho phép sửa server.
- Chưa có tài khoản Codex/Claude để thử.
