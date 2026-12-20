// Copyright 2019-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0 OR MIT
//
// Adapted from tauri-plugin-barcode-scanner 2.5.3 (BarcodeScannerPlugin.kt).
// The camera handling is the plugin's; the code is read here with ZXing
// instead of Google's ML Kit, so a scan needs no network and no Google
// service (#2869).

package dev.hebbian.ide.mobile

import android.Manifest
import android.app.Activity
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.util.Size
import android.view.ViewGroup
import android.webkit.WebView
import android.widget.FrameLayout
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import app.tauri.PermissionState
import app.tauri.annotation.Command
import app.tauri.annotation.Permission
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors

/**
 * The pairing scanner on Android: the camera behind the see-through webview,
 * and each frame searched for a QR code on the device.
 *
 * It answers the commands of `@tauri-apps/plugin-barcode-scanner` under that
 * plugin's name, so the app's scan screen is the same code on both phones; the
 * iPhone still runs the plugin itself. Only what the app asks for is here: QR
 * codes, windowed mode and the back camera. Checking and requesting the camera
 * permission are the base [Plugin]'s, from the annotation.
 */
@TauriPlugin(permissions = [Permission(strings = [Manifest.permission.CAMERA], alias = "camera")])
class QrScannerPlugin(private val activity: Activity) : Plugin(activity), ImageAnalysis.Analyzer {
  private lateinit var webView: WebView

  // Touched only on the analysis thread.
  private val reader = MultiFormatReader().apply {
    setHints(
      mapOf(
        DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
        // The desktop draws the code light on dark in its dark theme.
        DecodeHintType.ALSO_INVERTED to true,
      ),
    )
  }
  private val analysis = Executors.newSingleThreadExecutor()

  // Touched only on the main thread.
  private var pending: Invoke? = null
  private var previewView: PreviewView? = null
  private var cameraProvider: ProcessCameraProvider? = null

  override fun load(webView: WebView) {
    super.load(webView)
    this.webView = webView
  }

  @Command
  fun scan(invoke: Invoke) {
    if (getPermissionState("camera") != PermissionState.GRANTED) {
      invoke.reject("No permission to use camera. Did you request it yet?")
      return
    }
    activity.runOnUiThread {
      pending?.reject("cancelled")
      stop()
      pending = invoke
      start()
    }
  }

  @Command
  fun cancel(invoke: Invoke) {
    activity.runOnUiThread {
      pending?.reject("cancelled")
      pending = null
      stop()
      invoke.resolve()
    }
  }

  private fun start() {
    val preview = PreviewView(activity).apply {
      layoutParams = FrameLayout.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT,
      )
    }
    (webView.parent as ViewGroup).addView(preview)
    previewView = preview
    // The page draws the scan screen over the camera. Where no camera frame is,
    // before the camera starts and once it is taken away while the page still
    // shows that screen, the window behind shows through: black, not the white
    // of a phone in light mode.
    activity.window.setBackgroundDrawable(ColorDrawable(Color.BLACK))
    webView.bringToFront()
    webView.setBackgroundColor(Color.TRANSPARENT)

    val future = ProcessCameraProvider.getInstance(activity)
    future.addListener({
      // Cancelled, or replaced by another scan, before the camera was ready.
      if (previewView !== preview) return@addListener
      try {
        val provider = future.get()
        val camera = if (provider.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA)) {
          CameraSelector.DEFAULT_BACK_CAMERA
        } else {
          CameraSelector.DEFAULT_FRONT_CAMERA
        }
        val shown = Preview.Builder().build()
        shown.setSurfaceProvider(preview.surfaceProvider)
        val frames = ImageAnalysis.Builder()
          .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
          .setResolutionSelector(
            ResolutionSelector.Builder()
              .setResolutionStrategy(
                ResolutionStrategy(
                  Size(1280, 720),
                  ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER,
                ),
              )
              .build(),
          )
          .build()
        frames.setAnalyzer(analysis, this)
        provider.unbindAll()
        provider.bindToLifecycle(activity as LifecycleOwner, camera, shown, frames)
        cameraProvider = provider
      } catch (error: Exception) {
        pending?.reject(error.message ?: error.toString())
        pending = null
        stop()
      }
    }, ContextCompat.getMainExecutor(activity))
  }

  private fun stop() {
    cameraProvider?.unbindAll()
    cameraProvider = null
    previewView?.let { (it.parent as? ViewGroup)?.removeView(it) }
    previewView = null
  }

  override fun analyze(image: ImageProxy) {
    val text = try {
      decode(image)
    } finally {
      image.close()
    }
    if (text == null) return
    activity.runOnUiThread {
      val invoke = pending ?: return@runOnUiThread
      pending = null
      stop()
      invoke.resolve(JSObject().apply {
        put("content", text)
        put("format", "QR_CODE")
      })
    }
  }

  /** The text of a QR code in the frame's luminance plane, or null when none reads. */
  private fun decode(image: ImageProxy): String? {
    val plane = image.planes[0]
    val bytes = ByteArray(plane.buffer.remaining()).also { plane.buffer.get(it) }
    val luminance = PlanarYUVLuminanceSource(
      bytes, plane.rowStride, image.height, 0, 0, image.width, image.height, false,
    )
    return try {
      reader.decodeWithState(BinaryBitmap(HybridBinarizer(luminance))).text
    } catch (_: ReaderException) {
      null
    } finally {
      reader.reset()
    }
  }
}
