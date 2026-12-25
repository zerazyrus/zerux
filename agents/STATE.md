# STATE - in-flight work
Updated: 2026-12-25 by omp (claude-opus) on zera's Mac

## Goal
Zerux công khai trên GitHub, phát hành ngay trong repo này, chạy ổn với cả Codex, Claude và Antigravity.

## Checklist
- [x] Đủ các tính năng đã chốt cho bản đầu
- [x] Repo và app chỉ mang tên Zerux; repo công khai, runner và phát hành chung một chỗ
- [x] 0.2.1 phát hành 24/12/2026, đã cập nhật từ 0.2.0 bằng nút trong app
- [x] Chạy trên Windows, Linux và Mac Intel (0.3.0)
- [ ] Chạy thật với tài khoản Codex và Claude

## Current
Đã làm trên `main`, chưa phát hành: lưu và đổi nhiều tài khoản Antigravity (`agents/KNOWLEDGE.md`). Anh đã dùng thử bản cài tại chỗ và thấy ổn (25/12/2026); chờ anh bảo thì phát hành theo `RELEASING.md`.
0.3.1 (viền focus sau Esc, trả lời câu hỏi của agent) phát hành 25/12/2026: bản đầu tiên GitHub build, ký và đăng cả ba hệ bằng một workflow `release` (`RELEASING.md`).
0.3.0 thêm Windows, Linux, Mac Intel. Phần chưa có và chưa thử của từng hệ: `agents/KNOWLEDGE.md`.
0.2.2 (OMP thành provider, đăng nhập và quota CloudGO AI Gateway, xoá thread là xoá hẳn) phát hành 24/12/2026. Antigravity (`agy acp`) và OMP (`omp acp`) đã chạy thật; Codex và Claude chỉ mới chạy với agent giả.

## Next
0. Có máy Windows/Linux thật: cài 0.3.1, chạy một agent, thử khay hệ thống, bấm thông báo; khi có bản sau thì thử tự cập nhật.
1. Có tài khoản Codex/Claude: mở app, bật agent trong Settings > Providers, chạy thật mỗi bên một thread có sửa file, xin quyền, dừng giữa chừng; rồi thử ứng dụng MCP, `/goal`, `/compact`. Lỗi thì sửa trong `crates/server/src` và thêm vào test agent giả.
2. Chưa có tài khoản: hỏi anh chọn giữa giảm RAM/CPU (số đo ở `AGENTS.md`, `agents/KNOWLEDGE.md`) và thêm PMS/SFTP.
- Chờ anh dùng thử: thread giữ như giao diện gốc (Settled, Archive). Chưa làm màn History (gom mọi thread, Restore thread đã xoá, tự Archive) cho tới khi anh bảo. Delete đã xoá hẳn nội dung (xem `agents/KNOWLEDGE.md`, mục Thread), không khôi phục được.
3. Để sau: chữ ký Developer ID + notarize (hiện người tải phải bấm Open Anyway), trình duyệt mặc định, theme bằng file, chính sách quản trị.

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
- Lấy bản cập nhật của giao diện gốc cần hai script đổi tên, chỉ có trên máy anh (`../zerux-upstream/`).
