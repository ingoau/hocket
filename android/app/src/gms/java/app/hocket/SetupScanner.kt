package app.hocket

import android.content.Context
import com.google.mlkit.common.sdkinternal.MlKitContext
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning

/**
 * Scanning a coordinator join link's QR code with Google's code scanner: Play services draws the
 * camera UI, so the app needs no camera permission. [onResult] gets the code's text, [onError] runs
 * when the scanner could not start (no camera, its module not downloaded yet, ML Kit failing to set
 * itself up); cancelling calls neither.
 */
internal object SetupScanner {
    const val available = true

    fun scan(context: Context, onResult: (String) -> Unit, onError: () -> Unit) {
        val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        // getClient and startScan throw rather than fail the task when ML Kit can't set itself up;
        // that is a failed scan, not a crash. ML Kit is set up here, on the first scan, not at every
        // process start (the manifest removes its init provider).
        val scan = runCatching {
            MlKitContext.initializeIfNeeded(context)
            GmsBarcodeScanning.getClient(context, options).startScan()
        }
            .getOrElse { e ->
                android.util.Log.w("SetupScanner", "code scanner failed to start", e)
                onError()
                return
            }
        scan.addOnSuccessListener { code -> code.rawValue?.let(onResult) }
            .addOnFailureListener { onError() }
    }
}
