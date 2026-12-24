# STATE - in-flight work
Updated: 2026-12-24 by omp (claude-opus) on Zeras-MacBook-Pro

## Goal
Zerux công khai trên GitHub, phát hành ngay trong repo này, chạy ổn với cả Codex, Claude và Antigravity.

## Checklist
- [x] Đủ các tính năng đã chốt cho bản đầu
- [x] Repo và app chỉ mang tên Zerux; repo công khai, runner và phát hành chung một chỗ
- [x] 0.2.1 phát hành 24/12/2026, đã cập nhật từ 0.2.0 bằng nút trong app
- [ ] Chạy thật với tài khoản Codex và Claude

## Current
Không có code dở dang. Antigravity (`agy acp`) đã chạy thật; Codex và Claude chỉ mới chạy với agent giả.

## Next
1. Có tài khoản Codex/Claude: mở app, bật agent trong Settings > Providers, chạy thật mỗi bên một thread có sửa file, xin quyền, dừng giữa chừng; rồi thử ứng dụng MCP, `/goal`, `/compact`. Lỗi thì sửa trong `crates/server/src` và thêm vào test agent giả.
2. Chưa có tài khoản: hỏi anh chọn giữa giảm CPU lúc để yên (đo 23/12: 0,5-0,7% một nhân) và thêm PMS/SFTP (code Rust cũ: commit `27a80e8`, `crates/pms`, `crates/sftp`; nằm trong lịch sử nhánh `legacy`).
3. Để sau: chữ ký Developer ID + notarize (hiện người tải phải bấm Open Anyway), trình duyệt mặc định, theme bằng file, chính sách quản trị.

## Blockers / open questions
- Chưa có tài khoản Codex/Claude để thử.
- Ghi chú thiết kế từng bước (`docs/PLAN.md`, `docs/steps/`) đã bỏ khỏi repo này; đọc bằng `git show legacy-rewrite:docs/steps/<file>`. Remote `private` lưu `legacy` là `main`, còn `legacy-rewrite` là nhánh rewrite.
- Lấy bản cập nhật của giao diện gốc: chạy `../zerux-upstream/rename.py` và `remap_i18n.py` (ngoài repo, chỉ có trên máy anh) lên nguồn mới trước khi merge.
