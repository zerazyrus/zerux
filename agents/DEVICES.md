# Kế hoạch: dùng Zerux giữa các thiết bị

Xong khi: từ điện thoại (4G) và từ máy tính khác, anh ghép máy một lần rồi chat, duyệt quyền, dừng agent, xem diff, dùng terminal; điện thoại báo khi agent cần mình; một cửa sổ thấy thread của mọi máy.
Mỗi giai đoạn phát hành được riêng. Hết mỗi giai đoạn dừng lại cho anh thử trên máy thật.

## Đã có (`de34e58`)
- Đăng nhập, mã ghép một lần, danh sách và gỡ thiết bị (`auth.rs`); Settings > Devices; Tailscale (`remote.rs`); app iPhone (`ios/`).
- Giao diện còn nguyên bộ máy nhiều kết nối: `client-runtime/src/connection/` (registry, supervisor, onboarding, routes). Đã bỏ các màn thêm và quản lý máy.

## Quyết định
- Đường chính: server riêng của người dùng, qua đường hầm SSH ngược. Tailscale là đường thứ hai. Máy chạy Zerux không mở cổng nào.
- Server riêng chỉ chuyển tiếp: không lưu thread, không có phần mềm Zerux trên đó.
- HTTPS giải mã ở server riêng: ai có root ở đó thì điều khiển được Zerux. Chấp nhận, có ghi rõ trong Settings. Approve không chặn được trường hợp này.
- Địa chỉ server do người dùng nhập, không ghi vào repo.
- Thông báo đẩy đi bằng Web Push thẳng từ Zerux tới Apple/Google, nên cần web app ở màn hình chính. App iPhone ký miễn phí không nhận được.

## Giai đoạn 1: đường qua server riêng
Server (có sao lưu, chỉ thêm file mới):
- [ ] User `zerux` không shell; khoá SSH riêng cho mỗi máy tính, giới hạn `restrict,port-forwarding,permitlisten="127.0.0.1:<cổng>"`; chặn mở đường hầm chiều đi (`PermitOpen none`).
- [ ] Chứng chỉ, file nginx riêng: WebSocket, tắt buffer, tắt access log, giới hạn tần suất `/api/auth/browser-session`, cho file tới 50 MB. Mỗi máy tính một tên miền con và một cổng.
Zerux:
- [ ] `remote.rs` tách hai đường (`tailscale`, `own server`), bật được cả hai; `auth.rs` nhận nhiều tên miền thay cho một.
- [ ] Chạy `ssh -N -R` có sẵn của máy; khoá tạo riêng trong thư mục dữ liệu; ghim host key ở lần đầu; nối lại 1 giây tới 60 giây và ngay khi máy thức dậy; tắt app thì tiến trình chết theo.
- [ ] Settings > Devices: nhập tên miền, địa chỉ SSH, cổng; hiện khoá công khai cùng lệnh cài để chép; trạng thái Connected / Reconnecting / lý do lỗi.
- [ ] Thiết bị ghép qua server riêng nằm chờ tới khi bấm Approve trên máy tính. Có thông báo hệ thống khi có máy chờ.
- [ ] `docs/own-server.md`: hướng dẫn cho người khác tự dựng.
Kiểm: test với `ssh` giả (rớt mạng, sai khoá, cổng bị chiếm, host key đổi); máy chưa duyệt không đọc được gì; các web khác trên server vẫn trả lời như trước; đo độ trễ.
Anh thử: iPhone 4G ghép, chat, duyệt quyền, dừng agent; tắt Wi-Fi của Mac rồi bật lại.

## Giai đoạn 2: dùng tốt trên điện thoại
- [ ] Web app ở màn hình chính: ghép ngay bên trong, mở lại không phải ghép lại, có trang báo khi máy tính không trả lời.
- [ ] Chat: bàn phím không che ô nhập, tai thỏ và thanh dưới, gõ tiếng Việt, đính kèm ảnh từ máy ảnh, nút bấm từ 44 px.
- [ ] Duyệt quyền và trả lời câu hỏi bằng một tay; nút dừng luôn thấy.
- [ ] Diff và file một cột; terminal có hàng phím Esc, Tab, Ctrl, mũi tên.
- [ ] Vào lại app sau khi khoá màn hình: nối lại dưới 3 giây, không mất chữ đang gõ.
- [ ] Ẩn trên điện thoại những nút chỉ chạy được trên máy tính (mở Finder, trình soạn thảo).
Kiểm: chạy các luồng trên WebKit cỡ iPhone; sau đó iPhone thật.

## Giai đoạn 3: thông báo đẩy
- [ ] Server: khoá VAPID, bảng đăng ký theo thiết bị, gửi Web Push mã hoá. Gỡ thiết bị thì xoá đăng ký.
- [ ] Báo khi agent xin quyền, hỏi, chạy xong hoặc lỗi. Dùng cùng luật với `ThreadNotificationCoordinator.logic.ts`, chuyển sang server vì điện thoại đang tắt màn hình.
- [ ] Không gửi khi đang xem thread đó ở một thiết bị khác. Bấm vào mở đúng thread.
- [ ] Mặc định nội dung chỉ có tên thread, không có nội dung chat. Bật tắt theo từng thiết bị.
Kiểm: máy nhận giả lập giải mã được; iPhone thật lúc khoá màn hình.

## Giai đoạn 4: nhiều máy tính trong một cửa sổ
- [ ] Server: `/oauth/token` (đổi mã ghép lấy token), `/api/auth/websocket-ticket`, nhận `Authorization: Bearer`; CORS chỉ cho đường dùng token, không bao giờ cho cookie. `guard` vẫn chặn trang lạ dùng cookie.
- [ ] Token của máy khác lưu trong chỗ giữ mật khẩu của hệ điều hành, không để trong trang web.
- [ ] Màn Settings > Environments: thêm máy bằng link ghép, đổi tên, tắt, gỡ, xem lỗi kết nối. Bỏ bản đồ, tài khoản cloud, cân bằng tải.
- [ ] Sidebar gộp thread mọi máy, có nhãn máy; gộp dự án cùng git remote; chọn máy khi tạo thread. Máy tắt thì thread cũ vẫn thấy, chỉ đọc.
- [ ] Hai máy khác phiên bản: báo máy nào cần cập nhật thay vì lỗi lạ.
- [ ] Soát chỗ đang ngầm hiểu chỉ có một máy: đường dẫn file, terminal, Usage, cập nhật, thông báo.
Kiểm: hai server thật trên một máy, một cái bị tắt giữa chừng; trang lạ không dùng được token hay cookie.

## Giai đoạn 5: chạy ổn lâu dài
- [ ] Tuỳ chọn mở cùng máy và chạy khi đóng cửa sổ; tuỳ chọn giữ máy thức khi bật truy cập từ xa (hiện chỉ giữ thức khi agent đang chạy).
- [ ] Nhật ký ghép, duyệt, gỡ thiết bị trong Settings > Devices.
- [ ] Soát bảo mật toàn phần đăng nhập và đường hầm trước khi phát hành.
- [ ] Đo RAM, độ trễ, dữ liệu 4G; thử Windows và Linux qua workflow `release`.
- [ ] README, CHANGELOG, phát hành.

## Không làm
- Tài khoản và máy chủ trung gian chung cho mọi người, cân bằng tải, bản đồ máy, app native đầy đủ.

## Để sau, chỉ khi cần
- Wi-Fi chung không qua server, cài Zerux lên máy khác bằng SSH, chuyển thread giữa hai máy, agent máy này giao việc cho máy kia, app App Store (cần tài khoản Apple Developer trả phí).
