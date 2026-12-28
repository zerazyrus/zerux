# Reach Zerux through your own server

With a server on the internet and a domain, you can open Zerux on your computer from any browser, with nothing to install on the other device. The computer keeps an SSH tunnel to the server open; the server takes HTTPS and passes it on. No port is opened on the computer, and no Zerux software runs on the server.

**What to know first.** HTTPS ends on the server. Whoever has root there could read what passes and use Zerux on your computer, terminals included. Use only a server you trust.

The steps are for Ubuntu or Debian with nginx. Replace `zerux.example.com` with your domain, whose DNS record has to point to the server. Run everything as root.

## 1. A user that can do nothing but hold the tunnel

```sh
useradd --system --create-home --home-dir /var/lib/zerux --shell /usr/sbin/nologin zerux
install -d -o zerux -g zerux -m 700 /var/lib/zerux/.ssh
install -o zerux -g zerux -m 600 /dev/null /var/lib/zerux/.ssh/authorized_keys

# Only nginx (group www-data) may use the tunnel's end.
echo 'd /run/zerux 0750 zerux www-data -' > /etc/tmpfiles.d/zerux.conf
systemd-tmpfiles --create /etc/tmpfiles.d/zerux.conf

cat > /etc/ssh/sshd_config.d/70-zerux.conf <<'EOF'
Match User zerux
    AuthenticationMethods publickey
    # sshd refuses the socket too without this; no port opens to the outside.
    AllowTcpForwarding remote
    GatewayPorts no
    AllowStreamLocalForwarding remote
    StreamLocalBindUnlink yes
    StreamLocalBindMask 0111
    X11Forwarding no
    AllowAgentForwarding no
    PermitTTY no
    ForceCommand /usr/sbin/nologin
Match all
EOF
sshd -t && systemctl reload ssh
```

## 2. The computer's key

In Zerux on the computer, open Settings > Sharing & access, choose **Copy key command** and run it on the server. Each computer has a key of its own and needs a domain of its own. Whoever holds one of the keys could take over the domains of the others on this server, so add only computers that belong to you.

## 3. HTTPS

Get a certificate, for example with `certbot certonly --nginx -d zerux.example.com`, then save this as `/etc/nginx/sites-available/zerux`:

```nginx
map $http_upgrade $zerux_connection {
    default upgrade;
    ''      close;
}
limit_req_zone $binary_remote_addr zone=zerux_auth:1m rate=20r/m;

server {
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name zerux.example.com;
    ssl_certificate /etc/letsencrypt/live/zerux.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/zerux.example.com/privkey.pem;

    add_header Strict-Transport-Security "max-age=31536000" always;
    access_log off;
    client_max_body_size 100m;

    proxy_http_version 1.1;
    proxy_set_header Host zerux.example.com;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $zerux_connection;
    proxy_buffering off;
    proxy_request_buffering off;
    proxy_read_timeout 3600s;
    proxy_send_timeout 3600s;

    location ~ ^/(api/auth/browser-session|oauth/token)$ {
        limit_req zone=zerux_auth burst=10 nodelay;
        limit_req_status 429;
        proxy_pass http://unix:/run/zerux/zerux.example.com.sock;
    }
    # Zerux offers both only on the computer itself.
    location = /mcp { return 404; }
    location ^~ /api/hooks/ { return 404; }
    location / {
        proxy_pass http://unix:/run/zerux/zerux.example.com.sock;
    }

    # While the computer is away: a page that tries again by itself.
    error_page 502 504 @away;
    location @away {
        default_type text/html;
        add_header Strict-Transport-Security "max-age=31536000" always;
        add_header Cache-Control no-store always;
        return 502 '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta http-equiv="refresh" content="3"><title>Zerux</title><body style="font:17px system-ui;color-scheme:light dark;text-align:center;padding:30vh 24px 0"><h2>Your computer does not answer</h2><p>Check that it is awake and online and that Zerux is open there. This page tries again by itself.</p>';
    }
}

server {
    listen 80;
    listen [::]:80;
    server_name zerux.example.com;
    return 301 https://$host$request_uri;
}
```

```sh
ln -s ../sites-available/zerux /etc/nginx/sites-enabled/zerux
nginx -t && systemctl reload nginx
```

## 4. Turn it on

In Settings > Sharing & access enter the domain and the SSH address (`zerux@example.com`, or `zerux@example.com:2222` for another port) and turn on **Your own server**. When it says Connected, choose **Create link**, scan the code, compare the number on both screens and approve the device.

## When it does not connect

- **The server does not accept this computer's key**: the command of step 2 was not run on this server, or for another computer.
- **The server refused to open the tunnel**: check `/run/zerux` and the sshd settings of step 1.
- **The page says that your computer does not answer**: the computer sleeps, is offline, or Zerux is closed.
- **The server's key changed** after you installed it anew: Zerux names the file to delete.
