# Changelog

## Unreleased

- Detect efficiency and performance cores by comparing them, instead of a fixed 2 GHz cutoff
- Match task names longer than the kernel's 15-character limit
- Tune tasks with a PID of 99999 or higher
- Stop retrying permanent errors, so a run takes milliseconds
- Leave shared kernel workers alone
- Set the binary's permissions explicitly at install time (#4)
- Write one log per boot and keep the previous one as `main.log.old`
- Shrink the module zip from 63 MB to about 110 KB
