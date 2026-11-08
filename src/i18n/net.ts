// The banner shown when no wired Ethernet port of this computer is on the boards' network (10.0.0.x), with how to
// give it 10.0.0.1/24: one text for both editions, the full BASIR Station and BASIR Station HIL.

export const netFa = {
  title: "هیچ درگاه اترنت سیمی این کامپیوتر در شبکهٔ بردهای BASIR (10.0.0.x) نیست",
  body: "Station بردها را فقط از راه یک درگاه اترنت سیمی که نشانی IPv4 در 10.0.0.x دارد پیدا می‌کند و هرگز از Wi-Fi، پل‌ها، کانتینرها یا VPN استفاده نمی‌کند. چنین درگاهی پیدا نشد، پس جست‌وجویی انجام نمی‌شود.",
  fix: "روی درگاه اترنت سیمی که با کابل به برد وصل است، نشانی ثابت 10.0.0.1 با ماسک 255.255.255.0 (‎/24) بگذارید و دروازه (gateway) را خالی بگذارید.",
  linux: "اوبونتو: تنظیمات ← Network ← Wired ← چرخ‌دنده ← IPv4 ← Manual؛ یا در ترمینال:",
  linuxCmd: "sudo nmcli con mod \"Wired connection 1\" ipv4.method manual ipv4.addresses 10.0.0.1/24 && sudo nmcli con up \"Wired connection 1\"",
  windows: "ویندوز: Settings ← Network & Internet ← Ethernet ← IP assignment ← Edit ← Manual ← IPv4؛ یا در PowerShell با دسترسی مدیر:",
  windowsCmd: "New-NetIPAddress -InterfaceAlias \"Ethernet\" -IPAddress 10.0.0.1 -PrefixLength 24",
  now: "درگاه‌های اترنت سیمی: {list}",
  none: "هیچ",
  noAddr: "بدون نشانی IPv4",
  notUsed: "برای بردها به کار نمی‌رود: {list}",
  hide: "بستن",
  why: {
    wireless: "Wi-Fi",
    virtual: "مجازی",
    not_ethernet: "اترنت نیست",
    loopback: "loopback",
    down: "کابل وصل نیست یا خاموش است",
    unknown: "نوعش معلوم نیست",
  } as Record<string, string>,
  copy: "کپی",
  copied: "کپی شد",
};

export type NetStrings = typeof netFa;

export const netEn: NetStrings = {
  title: "No wired Ethernet port of this computer is on the BASIR boards' network (10.0.0.x)",
  body: "Station finds boards only through a wired Ethernet port with an IPv4 address in 10.0.0.x, never through Wi-Fi, bridges, containers or VPNs. No such port was found, so nothing is searched.",
  fix: "On the wired Ethernet port cabled to the board, set the static address 10.0.0.1 with mask 255.255.255.0 (/24) and leave the gateway empty.",
  linux: "Ubuntu: Settings → Network → Wired → gear → IPv4 → Manual; or in a terminal:",
  linuxCmd: "sudo nmcli con mod \"Wired connection 1\" ipv4.method manual ipv4.addresses 10.0.0.1/24 && sudo nmcli con up \"Wired connection 1\"",
  windows: "Windows: Settings → Network & Internet → Ethernet → IP assignment → Edit → Manual → IPv4; or in an administrator PowerShell:",
  windowsCmd: "New-NetIPAddress -InterfaceAlias \"Ethernet\" -IPAddress 10.0.0.1 -PrefixLength 24",
  now: "Wired Ethernet ports: {list}",
  none: "none",
  noAddr: "no IPv4 address",
  notUsed: "Not used for boards: {list}",
  hide: "Close",
  why: {
    wireless: "Wi-Fi",
    virtual: "virtual",
    not_ethernet: "not Ethernet",
    loopback: "loopback",
    down: "no cable or off",
    unknown: "kind unknown",
  } as Record<string, string>,
  copy: "Copy",
  copied: "Copied",
};
