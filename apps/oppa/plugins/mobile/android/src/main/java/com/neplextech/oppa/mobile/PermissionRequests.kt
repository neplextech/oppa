package com.neplextech.oppa.mobile

import android.app.Activity
import android.content.pm.PackageManager
import androidx.core.app.ActivityCompat

/**
 * Runtime permission prompts shown from the live activity.
 *
 * Tauri registers its permission launcher on the first activity of the
 * process. After that activity was replaced, prompts are requested directly
 * from the live activity, which forwards its result through
 * [OppaActivityHost.onRequestPermissionsResult].
 */
internal object PermissionRequests {
    private val pending = HashMap<Int, (Boolean) -> Unit>()

    /** Must be called on the main thread. A newer request replaces an older one. */
    fun request(activity: Activity, permission: String, requestCode: Int, done: (Boolean) -> Unit) {
        pending.remove(requestCode)?.invoke(
            ActivityCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED
        )
        pending[requestCode] = done
        ActivityCompat.requestPermissions(activity, arrayOf(permission), requestCode)
    }

    fun complete(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        val done = pending.remove(requestCode) ?: return
        done(permissions.isNotEmpty() && grantResults.all { it == PackageManager.PERMISSION_GRANTED })
    }
}
