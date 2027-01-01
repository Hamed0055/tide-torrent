# Tide 0.4.2 startup on HDD

Tide ran in the tray with one shared aria2c 1.37.0 process on Linux x86_64,
with ext4 on a rotating disk. Each profile held four private 96 MiB seeds,
two with stored file lists and two without. Each version used its own
isolated profile. The tracker ran on loopback and returned no peers.
The benchmark evicted only the generated payloads before each launch.

| Build and launch | Listener ready | All four seeding | HDD reads | HDD writes |
| --- | ---: | ---: | ---: | ---: |
| 0.4.1 restart | 91 ms | 5.097 s | 384 MiB | 4 KiB |
| 0.4.2 first verification | 92 ms | 5.113 s | 384 MiB | 4 KiB |
| 0.4.2 fast resume | 91 ms | 0.261 s | 0 MiB | 4 KiB |
| 0.4.2 one timestamp changed | 89 ms | 2.206 s | 96 MiB | 4 KiB |

Restart rows are medians of five paired launches with alternating order.
First verification and the changed timestamp are single control runs.
After a clean quit, unchanged seeds were ready 94.9% sooner. Changing one
timestamp triggered a read of just that torrent. The four control files and
JSON cache totaled 453 bytes of contents, excluding filesystem overhead.

Listener time ends when the Unix socket appears. Seeding time ends at the
last distinct zero-bytes-left tracker announce. Disk figures come from
Linux process I/O counters for Tide and aria2c 400 ms after that announce.
They exclude shutdown, cached reads and unrelated activity. Zero recorded
disk reads does not mean that Tide skipped reading metadata from memory.
These measurements cover background startup, not the time to draw a window
or to find public peers.

Reproduce with the [startup benchmark](startup.py) and the
[measurement instructions](../DEVELOPING.md#background-startup-on-a-rotating-disk).

## Individual trials

```text
4 x 96 MiB; median of 5 paired trials
version, socket_s, all_seeds_s, disk_read_MiB, disk_write_MiB
Tide 0.4.2 first, 0.0917, 5.1130, 384.0039, 0.0039
Tide 0.4.1, 0.0916, 5.1385, 384.0352, 0.0039
Tide 0.4.2, 0.0917, 0.2598, 0.0000, 0.0039
Tide 0.4.2, 0.0935, 0.2795, 0.0000, 0.0039
Tide 0.4.1, 0.0908, 5.0942, 384.0000, 0.0039
Tide 0.4.1, 0.0936, 5.4201, 384.0000, 0.0039
Tide 0.4.2, 0.0900, 0.2547, 0.0000, 0.0039
Tide 0.4.2, 0.0906, 0.2609, 0.0000, 0.0039
Tide 0.4.1, 0.0889, 5.0972, 384.0000, 0.0039
Tide 0.4.1, 0.0883, 5.0850, 384.0000, 0.0039
Tide 0.4.2, 0.0887, 0.2610, 0.0000, 0.0039
Tide 0.4.1 median, 0.0908, 5.0972, 384.0000, 0.0039
Tide 0.4.2 median, 0.0906, 0.2609, 0.0000, 0.0039
Resume storage: 453 bytes in 5 files
Tide 0.4.2 one changed, 0.0889, 2.2057, 96.0000, 0.0039
```
