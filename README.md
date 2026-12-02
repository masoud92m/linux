# Linux Scripts & Customizations (Manjaro / KDE Plasma 6)

مجموعه اسکریپت‌ها و شخصی‌سازی‌های لینوکس، مرتب‌شده به ترتیب:

---

## 1. `agy-acc` — مدیریت اکانت‌های Antigravity
ابزار ترمینالی (TUI + Fish function) برای ذخیره و سوییچ سریع بین چند اکانت Antigravity.

- **نصب:**
  ```bash
  cd agy-acc && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **استفاده:** در ترمینال Fish دستور `agy-acc` را اجرا کنید.
- **حذف:**
  ```bash
  ./uninstall.sh
  ```

---

## 2. `iran-lionsun-flag` — ایموجی پرچم شیر و خورشید
جایگزینی ایموجی پرچم ایران با نسخه شیر و خورشید در سیستم، مرورگرها (Firefox / Brave) و تلگرام.

- **نصب (کاربر جاری):**
  ```bash
  cd iran-lionsun-flag && chmod +x install.sh
  ./install.sh
  ```
  *(برای نصب سیستمی به همراه قفل آپدیت پکمن: `./install.sh --system`)*
- **حذف:**
  ```bash
  ./install.sh --uninstall
  ```

---

## 3. `plasma-matrix-lockscreen` — لاک‌اسکرین زنده ماتریکس
تبدیل صفحه قفل KDE Plasma 6 به مانیتور CRT زنده فیلم ماتریکس (شیدر GPU)؛ در حالت قفل فقط ماتریکس خالص نمایش داده می‌شود و با حرکت ماوس یا زدن کلید، فرم لاگین ظاهر می‌شود.

- **نصب:**
  ```bash
  cd plasma-matrix-lockscreen && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **تنظیمات ظاهر:** `kcmshell6 kcm_screenlocker`
- **حذف و بازگردانی:**
  ```bash
  ./uninstall.sh
  ```

---

## 4. `plasma-vertical-osd` — نمایشگر عمودی صدا و نور (OSD)
تغییر OSD پیش‌فرض KDE Plasma 6 به حالت عمودی و جمع‌وجور در گوشه بالا-راست مانیتور اصلی.

- **نصب:**
  ```bash
  cd plasma-vertical-osd && chmod +x install.sh uninstall.sh
  ./install.sh
  ```
- **حذف و بازگردانی:**
  ```bash
  ./uninstall.sh
  ```
