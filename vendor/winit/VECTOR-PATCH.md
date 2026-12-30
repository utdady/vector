# Vector patch on winit 0.30.13

eframe 0.32 needs winit 0.30. Upstream 0.30.13 unwraps X11 geometry queries.
Closing a window can destroy it on the X server before DestroyNotify is
handled, and eframe then queries size and position while saving the window.
Those unwraps abort a `panic = "abort"` release build.

This copy makes those queries fail or fall back to the last cached size and
position instead of panicking. Drop the patch once Vector can take a winit
that already returns errors for a destroyed X11 window.
