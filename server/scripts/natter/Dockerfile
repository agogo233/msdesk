# 家宽中继打洞容器（自建镜像）：单文件 natter.py，无第三方依赖。
# @author kongweiguang
#
# 构建：docker build -t nndesk-natter .
# 运行：需 `network_mode: host` 与 `NET_ADMIN`（nftables 转发）；
# 环境变量：RELAY_ADMIN_TOKEN、RELAY_ADMIN_URL（主 server base）、
# HOME_API_URL（家宽实例 API 基址，读 QAD 证书）、DDNS_DOMAIN（对外域名，证书 SAN 覆盖）。
FROM python:3.12-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends curl nftables ca-certificates \
    && rm -rf /var/lib/apt/lists/*

COPY natter.py /natter.py
COPY notify.sh /notify.sh
COPY entrypoint.sh /entrypoint.sh

RUN chmod +x /notify.sh /entrypoint.sh

ENTRYPOINT ["/entrypoint.sh"]
