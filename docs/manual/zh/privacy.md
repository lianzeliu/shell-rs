---
title: "隐私"
description: "了解云同步发送的数据。"
sidebar:
  order: 150
---

ShellRS 不检查更新、不发送使用统计，开始页也不显示推广。主动连接主机或开启同步时的数据传输另有说明。

## 同步

开启[同步](sync.md)后，ShellRS 在本机加密整个文件。设备名称、操作系统和 ShellRS 版本也包含在密文中。

使用文件夹同步时，ShellRS 将文件写入选定的文件夹，由网盘客户端上传。使用 WebDAV 或 S3 时，ShellRS 直接上传到指定服务器或存储桶。两种方式都不经过 ShellRS 自有的同步服务器。
