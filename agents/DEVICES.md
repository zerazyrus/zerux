# Kế hoạch: dùng Zerux giữa các thiết bị

Xong khi: từ điện thoại (4G) và từ máy tính khác, anh ghép máy một lần rồi chat, duyệt quyền, dừng agent, xem diff, dùng terminal; điện thoại báo khi agent cần mình; một cửa sổ thấy thread của mọi máy.
Mỗi giai đoạn phát hành được riêng. Hết mỗi giai đoạn dừng lại cho anh thử trên máy thật.

## Đã có (`de34e58`)
- Đăng nhập, mã ghép một lần, danh sách và gỡ thiết bị (`auth.rs`); Tailscale (`remote.rs`); app iPhone (`ui/apps/mobile`).
- Giao diện còn nguyên bộ máy nhiều kết nối: `client-runtime/src/connection/` (registry, supervisor, onboarding, routes). Đã bỏ các màn thêm và quản lý máy.

## Quyết định
- Đường chính: server riêng của người dùng, qua đường hầm SSH ngược. Tailscale là đường thứ hai. Máy chạy Zerux không mở cổng nào.
- Server riêng chỉ chuyển tiếp: không lưu thread, không có phần mềm Zerux trên đó.
- HTTPS giải mã ở server riêng: ai có root ở đó thì điều khiển được Zerux. Chấp nhận, có ghi rõ trong Settings. Approve không chặn được trường hợp này.
- Đăng nhập Google để các máy tự thấy nhau (anh đổi ý ngày 27/12/2026, thay cho "không làm tài khoản"): máy chủ tài khoản `zerux-connect` chạy trên server của người dùng, không phải dịch vụ chung. SSH và Tailscale vẫn giữ.
- Giao diện và quy trình theo mẫu gốc của giao diện (anh chốt 28/12/2026): đăng nhập ở cuối thanh Settings, trang Environments và Sharing & access, máy cùng tài khoản tự nối. Duyệt thiết bị mới là công tắc theo từng máy, mặc định tắt.
- Địa chỉ server do người dùng nhập, hoặc đóng sẵn lúc build bằng `ZERUX_CONNECT_URL` trong `.build.env` (git bỏ qua); không ghi vào repo.
- Điện thoại dùng app iPhone ký lại mỗi 7 ngày (anh chốt), không thay bằng web app. Máy tính thứ hai là Windows.
- Thông báo đẩy gác lại (anh chốt 29/12/2026): app ký miễn phí không nhận được thông báo của Apple, chờ tài khoản Apple Developer trả phí rồi làm qua APNs. Không làm Web Push thay.

## Giai đoạn 1: đường qua server riêng (code xong, chờ anh thử trên iPhone)
Cách dựng server ở `docs/own-server.md`, thiết kế và bẫy ở `agents/KNOWLEDGE.md`. Đã chạy thật qua server của anh bằng trình duyệt khổ iPhone: ghép, từ chối, duyệt, chat, rớt đường hầm rồi tự nối lại (khoảng 2 giây), độ trễ khoảng 165 ms.
- Thay kế hoạch: đường hầm nối vào socket trên server thay cho cổng, nên không phải chọn cổng và chương trình khác trên đó không chiếm được.
- Không có thông báo hệ thống khi thiết bị chờ duyệt: mã chỉ sống khi hộp ghép đang mở, hộp đó tự hiện nút Approve.
Anh thử: iPhone 4G ghép, chat, duyệt quyền, dừng agent; tắt Wi-Fi của Mac rồi bật lại.

## App iPhone viết riêng (React Native, `ui/apps/mobile`)
Thay hẳn khung web trước đây; `scripts/mobile.sh` build và cài. `devicectl` báo `unavailable` là Mac chưa thấy máy: cắm cáp dữ liệu, mở khoá cả hai rồi chờ khoảng nửa phút.
- [x] Phần 1: đăng nhập, ghép bằng mã, danh sách thread, chat (chờ anh duyệt trên iPhone và đăng nhập Google thật)
- [x] Phần 2: duyệt quyền, câu hỏi, diff, git, file, terminal, đính kèm, thao tác thread (đã rà trên Simulator với agent giả)
- [x] Phần 3: Usage, Settings, nhiều máy, Sharing & access, duyệt thiết bị, tài khoản (dịch vụ thật với Google giả)
Không có: xem trước trình duyệt (server không truyền trang), thông báo đẩy, widget, chia sẻ từ app khác (Apple ID miễn phí không ký được).

## Giai đoạn 2: dùng tốt trên điện thoại (anh dùng thấy ổn 29/12/2026; các mục dưới chưa kiểm từng cái)
- [ ] Chat: bàn phím không che ô nhập, tai thỏ và thanh dưới, gõ tiếng Việt, đính kèm ảnh từ máy ảnh, nút bấm từ 44 px.
- [ ] Duyệt quyền và trả lời câu hỏi bằng một tay; nút dừng luôn thấy.
- [ ] Diff và file một cột; terminal có hàng phím Esc, Tab, Ctrl, mũi tên.
- [ ] Vào lại app sau khi khoá màn hình: nối lại dưới 3 giây, không mất chữ đang gõ.
- [ ] Ẩn trên điện thoại những nút chỉ chạy được trên máy tính (mở Finder, trình soạn thảo).
Kiểm trên iPhone thật.

## Giai đoạn 3: thông báo đẩy (gác lại, xem Quyết định; các mục dưới viết cho Web Push, phải viết lại cho APNs)
- [ ] Server: khoá VAPID, bảng đăng ký theo thiết bị, gửi Web Push mã hoá. Gỡ thiết bị thì xoá đăng ký.
- [ ] Báo khi agent xin quyền, hỏi, chạy xong hoặc lỗi. Dùng cùng luật với `ThreadNotificationCoordinator.logic.ts`, chuyển sang server vì điện thoại đang tắt màn hình.
- [ ] Không gửi khi đang xem thread đó ở một thiết bị khác. Bấm vào mở đúng thread.
- [ ] Mặc định nội dung chỉ có tên thread, không có nội dung chat. Bật tắt theo từng thiết bị.
Kiểm: máy nhận giả lập giải mã được; iPhone thật lúc khoá màn hình.

## Giai đoạn 4: nhiều máy tính trong một cửa sổ (code xong, chờ anh thử PC Windows)
Thiết kế ở `agents/KNOWLEDGE.md`. Đã thử bằng hai server trên một máy: thêm bằng link hoặc địa chỉ và mã, duyệt bằng số, dự án, chat, ảnh, file, terminal, tắt máy kia giữa chừng rồi tự nối lại (khoảng 5 giây), tắt, gỡ, thu hồi, ghép lại.
- Chỗ thêm máy nằm trong Settings > Environments, chỉ hiện trong app desktop. Không có đổi tên máy.
- [ ] Mở `localhost` của máy kia (đường hầm cho trang xem trước): hiện báo không mở được, không mở nhầm localhost của máy này.
- [ ] Hai máy khác phiên bản: xem câu báo khi có hai bản khác nhau thật.
Anh thử: từ PC Windows thêm Mac, chat, terminal, gập Mac lại rồi mở ra.

## Đăng nhập Google (code xong, chờ anh thử hai máy thật)
Cách dựng ở `docs/account-server.md`, thiết kế ở `agents/KNOWLEDGE.md`. Đã thử bằng hai server, dịch vụ thật và Google giả: đăng nhập, công bố máy, tự nối, bật duyệt rồi duyệt hoặc từ chối, Create link và mã QR, gỡ khỏi máy này, thu hồi, Deregister, đăng xuất, điện thoại.
- [ ] Đăng nhập bằng Google thật trên Mac và PC Windows.
- [x] App iPhone: đăng nhập Google qua trình duyệt hệ thống, máy cùng tài khoản tự vào danh sách.
- [ ] Đăng nhập Google thật trên iPhone.

## Giai đoạn 5: chạy ổn lâu dài
- [ ] Tuỳ chọn mở cùng máy và chạy khi đóng cửa sổ; tuỳ chọn giữ máy thức khi bật truy cập từ xa (hiện chỉ giữ thức khi agent đang chạy).
- [ ] Nhật ký ghép, duyệt, gỡ thiết bị trong Settings > Sharing & access.
- [x] Soát bảo mật phần đăng nhập và đường hầm trước 0.5.0.
- Bỏ (29/12/2026): siết thêm `zerux-connect` (tên máy từ bí mật riêng, giới hạn luồng, giới hạn đăng nhập theo địa chỉ). Chỉ xem lại nếu mở dịch vụ cho người ngoài.
- [ ] Đo RAM, độ trễ, dữ liệu 4G; thử Windows và Linux qua workflow `release`.
- [x] README, CHANGELOG, phát hành (0.5.0).

## Không làm
- Máy chủ tài khoản chung cho mọi người, cân bằng tải, bản đồ máy, trang thiết bị giả lập.

## Để sau, chỉ khi cần
- Wi-Fi chung không qua server, cài Zerux lên máy khác bằng SSH, chuyển thread giữa hai máy, agent máy này giao việc cho máy kia, app App Store (cần tài khoản Apple Developer trả phí).
