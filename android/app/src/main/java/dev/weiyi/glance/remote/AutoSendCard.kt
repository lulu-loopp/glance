package dev.weiyi.glance.remote

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleResumeEffect
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * New photos and new videos sent by themselves to [pc] (one of [pcs], those paired), each turned on by itself (videos
 * may be large, and are not always wanted): turned on, what it is asked for (and the notice), the PC asked whether it
 * receives and told this phone's certificate, then the system asked to let the app be in the background; then whether
 * screenshots go with the photos, and whether it is told. Sent to another PC, it says so: turned on here, what is turned
 * on is sent here instead, alone. Held in the background, it says so, and asks again.
 */
@Composable
fun AutoSendCard(pc: Pc, pcs: List<Pc>) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var to by remember { mutableStateOf(AutoSend.to(context)) }
    var photosOn by remember { mutableStateOf(AutoSend.photos(context)) }
    var videosOn by remember { mutableStateOf(AutoSend.videos(context)) }
    var screenshots by remember { mutableStateOf(AutoSend.screenshots(context)) }
    var notice by remember { mutableStateOf(AutoSend.notice(context)) }
    // The kind being turned on, while the PC is asked.
    var turning by remember { mutableStateOf<Char?>(null) }
    // Why it could not be done, said over the page.
    var trouble by remember { mutableStateOf<String?>(null) }
    val here = to == pc.key
    val sendsPhotos = here && photosOn
    val sendsVideos = here && videosOn

    fun granted(permission: String) = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
    val modern = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
    // (Android 13 on asks for photos and videos apart; before, for the storage.)
    val photos = AutoSend.permission('i')
    val movies = AutoSend.permission('v')
    // Whether each kind may be read: taken away in the system's settings, none of it is sent till it may again.
    var photosReadable by remember { mutableStateOf(granted(photos)) }
    var videosReadable by remember { mutableStateOf(granted(movies)) }
    // Whether the system lets the app be in the background: held there, nothing is sent till it is opened.
    var unheld by remember { mutableStateOf(AutoSend.unheld(context)) }
    val lettingGo = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { unheld = AutoSend.unheld(context) }
    fun letGo() = lettingGo.launch(AutoSend.letGo(context))
    // Whether photos were found only long after they were taken, where the system said it lets the app be.
    var held by remember { mutableStateOf(AutoSend.held(context)) }
    // Back from elsewhere (the system's settings, perhaps), it is read again as it is now.
    LifecycleResumeEffect(pc.key) {
        to = AutoSend.to(context)
        photosOn = AutoSend.photos(context)
        videosOn = AutoSend.videos(context)
        val was = photosReadable to videosReadable
        photosReadable = granted(photos)
        videosReadable = granted(movies)
        unheld = AutoSend.unheld(context)
        held = AutoSend.held(context)
        val given = (photosReadable && !was.first) || (videosReadable && !was.second)
        if (given && to != null) kotlin.concurrent.thread(name = "auto-send-resume") { AutoSend.resume(context.applicationContext) }
        // What was taken meanwhile is looked at: found long after it was taken, the system held the app.
        if (to != null && (photosReadable || videosReadable)) scope.launch {
            withContext(Dispatchers.IO) { AutoSend.look(context.applicationContext) }
            held = AutoSend.held(context)
        }
        onPauseOrDispose {}
    }
    // Android 14 on lets its user give some photos and videos alone: then new ones are not seen.
    val some = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE

    var after by remember { mutableStateOf<() -> Unit>({}) }
    val asking = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { after() }
    fun ask(permissions: List<String>, then: () -> Unit) {
        val missing = permissions.filterNot(::granted).distinct()
        if (missing.isEmpty()) return then()
        after = then
        asking.launch(missing.toTypedArray())
    }

    /** [kind] (`i` photos, `v` videos) sent to this PC from now on: here already, beside what is; else here, alone. */
    fun turnOn(kind: Char) {
        val permission = if (kind == 'v') movies else photos
        val wanted = listOf(permission) + listOfNotNull(
            Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED.takeIf { some },
            Manifest.permission.POST_NOTIFICATIONS.takeIf { modern && notice },
        )
        ask(wanted) {
            when {
                granted(permission) -> {}
                some && granted(Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED) -> return@ask run { trouble = context.getString(if (kind == 'v') R.string.auto_videos_partial else R.string.auto_partial) }
                else -> return@ask run { trouble = context.getString(if (kind == 'v') R.string.auto_videos_denied else R.string.auto_denied) }
            }
            if (kind == 'v') videosReadable = true else photosReadable = true
            if (here) {
                AutoSend.setKind(context, kind, true)
                if (kind == 'v') videosOn = true else photosOn = true
                return@ask
            }
            turning = kind
            scope.launch {
                val failed = withContext(Dispatchers.IO) {
                    try {
                        AutoSend.turnOn(context, pc, photos = kind == 'i', videos = kind == 'v')
                        null
                    } catch (off: AutoSend.Off) {
                        context.getString(R.string.auto_pc_off)
                    } catch (away: Failure.Unreachable) {
                        context.getString(R.string.auto_unreachable)
                    } catch (refused: Failure.Refused) {
                        context.getString(R.string.auto_refused)
                    } catch (failed: Failure.Failed) {
                        context.getString(R.string.auto_said, failed.why)
                    }
                }
                turning = null
                to = AutoSend.to(context)
                photosOn = AutoSend.photos(context)
                videosOn = AutoSend.videos(context)
                held = AutoSend.held(context)
                trouble = failed
                if (failed == null && !AutoSend.unheld(context)) letGo()
            }
        }
    }

    /** [kind] sent no more: nothing else sent, it is turned off. */
    fun turnOff(kind: Char) {
        if ((if (kind == 'v') sendsPhotos else sendsVideos)) {
            AutoSend.setKind(context, kind, false)
        } else {
            AutoSend.turnOff(context)
            to = null
        }
        if (kind == 'v') videosOn = false else photosOn = false
    }

    trouble?.let { Tell(stringResource(R.string.auto_failed), it, stringResource(R.string.close)) { trouble = null } }
    Text(pc.name, color = Dim, fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 16.dp, top = 8.dp))
    Panel {
        Column(Modifier.animateContentSize()) {
            val elsewhere = pcs.firstOrNull { it.key == to && it.key != pc.key }
            val photosWhat = when {
                elsewhere != null -> stringResource(R.string.auto_send_elsewhere, elsewhere.name)
                sendsPhotos && !photosReadable -> stringResource(R.string.auto_no_access)
                else -> stringResource(R.string.auto_send_what)
            }
            Line(stringResource(R.string.auto_send), photosWhat) {
                Toggle(sendsPhotos, stringResource(R.string.auto_send), enabled = turning == null) { wanted -> if (wanted) turnOn('i') else turnOff('i') }
            }
            Rule()
            Line(stringResource(R.string.auto_send_videos), if (sendsVideos && !videosReadable) stringResource(R.string.auto_videos_no_access) else null) {
                Toggle(sendsVideos, stringResource(R.string.auto_send_videos), enabled = turning == null) { wanted -> if (wanted) turnOn('v') else turnOff('v') }
            }
            // (What is captured of the screen, pictures and recordings alike: chosen while either kind is sent.)
            if (sendsPhotos || sendsVideos) {
                Rule()
                Line(stringResource(R.string.auto_screenshots), null) {
                    Toggle(screenshots, stringResource(R.string.auto_screenshots)) { AutoSend.setScreenshots(context, it); screenshots = it }
                }
            }
            if (here) {
                // Held in the background: the system's question where it was not let be, else its settings for the app.
                if ((photosReadable || videosReadable) && (!unheld || held)) {
                    Rule()
                    Line(stringResource(R.string.auto_held), stringResource(if (unheld) R.string.auto_held_late else R.string.auto_held_what)) {
                        if (unheld) {
                            Words(stringResource(R.string.auto_held_settings), Accent) { context.startActivity(AutoSend.settings(context)) }
                        } else {
                            Words(stringResource(R.string.auto_held_allow), Accent, press = ::letGo)
                        }
                    }
                }
                Rule()
                Line(stringResource(R.string.auto_notice), null) {
                    Toggle(notice, stringResource(R.string.auto_notice)) { wanted ->
                        AutoSend.setNotice(context, wanted)
                        notice = wanted
                        if (wanted && modern) ask(listOf(Manifest.permission.POST_NOTIFICATIONS)) {}
                    }
                }
            }
        }
    }
}
