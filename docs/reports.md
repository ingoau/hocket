# Reporting bugs with Errata

In **Settings → Advanced → Developer diagnostics**, turn on Errata. On desktop
enter your HTTPS Errata server address and choose **Save and reload**. The
reload lets Electron allow that origin in the main window's network policy.
Use **Add device** in your Errata project for each installation. Paste the code
in the composer the first time you write a note.

Choose **New Errata note** in diagnostics, press **Alt+Shift+F** on desktop,
or open Android's developer menu with a shake in developer mode. Hocket
remembers which screen you came from. You can attach screenshots and
recordings yourself in the composer.

## Choosing logs

The picker starts collecting this device's recent diagnostics. With developer
mode on, it also asks the Connect room for the coordinator and peer devices'
logs, joining a running collection or reusing a recent one. A peer answers
only while its own developer mode is on. Only accounts named by the operator
with `--diagnostics-user` get the hosted coordinator's full process log,
which can include activity in other rooms. Other accounts get its version.

Only this device is checked initially. Choose **Continue** to attach one
UTF-8 file per checked, ready source. You can go ahead while other devices
are still answering. Late replies won't be added. **Skip diagnostics** opens
a note without any logs. Android's share sheet also goes directly to Errata.
Copy, save and share on the diagnostics page still export the full bundle
independently of Errata.

The desktop and Android SDKs send notes directly to the paired Errata project.
The project can see the note. Attachments start private to the uploader, which
includes agents acting as that user. Review files before sharing with the
project. Logs can include accounts, paths and server addresses. The uploader
can edit text attachments in the dashboard after sending.

Errata queues submitted notes locally for retry on the original server,
project and user account. Previously queued uploads can still retry after
switching Errata off. To discard a pending note, delete it in the composer.
Disconnect to forget the pairing code. The server's attachment size limit
applies to individual files, including recordings.

## Implementation

Progress events carry source IDs and status. `Query::DiagnosticsSource`
reads a completed answer by request ID and source ID while other peers are
still responding or from the most recent completed request. Hocket makes
desktop `File` objects or temporary Android files and passes them to the
[web](https://github.com/ingoau/errata/blob/07230bc3564afa98bf07d6fdf07322e1df4eae95/docs/web.md)
or [Android](https://github.com/ingoau/errata/blob/07230bc3564afa98bf07d6fdf07322e1df4eae95/docs/android.md)
SDK. The coordinator receives no Errata credentials.

## Upgrading a coordinator

Finish any pending coordinator uploads before upgrading. Export or archive
old reports with the previous binary if needed. Remove obsolete
`--no-reports` and `--reports-quota-mb` options. The new coordinator neither
serves nor purges the old `<data-dir>/reports` directory. Operators should
remove it when no longer needed. No existing reports are forwarded to Errata.

If an old client upload was interrupted, check the core data directory's
`report-upload/`, desktop user data's `report-staging/` and Android's
`cache/report-staging/`. Delete abandoned copies once you have saved any
files you still need.
