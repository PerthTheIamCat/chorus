package com.chorus.mobile

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation.NavType
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navArgument
import com.chorus.mobile.state.ChorusViewModel
import com.chorus.mobile.ui.screens.ChangesScreen
import com.chorus.mobile.ui.screens.FileDiffScreen
import com.chorus.mobile.ui.screens.PairScreen
import com.chorus.mobile.ui.screens.SessionsScreen
import com.chorus.mobile.ui.screens.SettingsScreen
import com.chorus.mobile.ui.screens.ThreadScreen
import com.chorus.mobile.ui.theme.ChorusTheme

class MainActivity : ComponentActivity() {

    private val viewModel: ChorusViewModel by viewModels {
        val app = application as ChorusApplication
        val deviceName = listOfNotNull(Build.MANUFACTURER, Build.MODEL)
            .joinToString(" ")
            .trim()
            .ifBlank { "Android" }
        ChorusViewModel.Factory(
            pairingStore = app.pairingStore,
            apiClient = app.apiClient,
            sseClient = app.sseClient,
            defaultDeviceName = deviceName,
            nearbyMacs = app.nearbyMacs,
        )
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handlePairIntent(intent)

        setContent {
            ChorusTheme {
                ChorusNavApp(viewModel = viewModel)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handlePairIntent(intent)
    }

    private fun handlePairIntent(intent: Intent?) {
        val data = intent?.data ?: return
        if ("chorus".equals(data.scheme, ignoreCase = true) &&
            "pair".equals(data.host, ignoreCase = true)
        ) {
            viewModel.onIncomingPairLink(data.toString())
        }
    }
}

private object Routes {
    const val PAIR = "pair"
    const val SESSIONS = "sessions"
    const val THREAD = "thread/{sessionId}"
    const val CHANGES = "changes/{sessionId}"
    const val DIFF = "diff/{sessionId}?path={path}"
    const val SETTINGS = "settings"

    fun thread(sessionId: String) = "thread/${Uri.encode(sessionId)}"
    fun changes(sessionId: String) = "changes/${Uri.encode(sessionId)}"
    fun diff(sessionId: String, path: String) =
        "diff/${Uri.encode(sessionId)}?path=${Uri.encode(path)}"
}

@Composable
private fun ChorusNavApp(viewModel: ChorusViewModel) {
    val uiState by viewModel.uiState.collectAsStateWithLifecycle()
    val navController = rememberNavController()
    val startDestination = remember { if (uiState.isPaired) Routes.SESSIONS else Routes.PAIR }

    // Automatically react to pair / unpair (including 401 unauthorized)
    LaunchedEffect(uiState.isPaired) {
        val currentRoute = navController.currentDestination?.route
        if (!uiState.isPaired && currentRoute != Routes.PAIR) {
            navController.navigate(Routes.PAIR) {
                popUpTo(0) { inclusive = true }
                launchSingleTop = true
            }
        } else if (uiState.isPaired && currentRoute == Routes.PAIR) {
            navController.navigate(Routes.SESSIONS) {
                popUpTo(Routes.PAIR) { inclusive = true }
                launchSingleTop = true
            }
        }
    }

    NavHost(
        navController = navController,
        startDestination = startDestination,
    ) {
        composable(Routes.PAIR) {
            LifecycleStartEffect(Unit) {
                viewModel.findMacs()
                onStopOrDispose { viewModel.stopFindingMacs() }
            }
            PairScreen(
                state = uiState.pair,
                onLinkChanged = viewModel::onPairLinkChanged,
                onDeviceNameChanged = viewModel::onDeviceNameChanged,
                onSubmit = viewModel::submitPairing,
                onMac = viewModel::knock,
                onSame = viewModel::digitsMatch,
                onCancel = viewModel::cancelKnock,
            )
        }

        composable(Routes.SESSIONS) {
            SessionsScreen(
                state = uiState.sessions,
                connectionStatus = uiState.connectionStatus,
                onSearchQueryChanged = viewModel::onSearchQueryChanged,
                onRefresh = { viewModel.refreshSessions(isPullToRefresh = true) },
                onRetry = viewModel::reconnectNow,
                onSessionClick = { sessionId ->
                    navController.navigate(Routes.thread(sessionId))
                },
                onOpenSettings = {
                    navController.navigate(Routes.SETTINGS)
                },
            )
        }

        composable(
            route = Routes.THREAD,
            arguments = listOf(navArgument("sessionId") { type = NavType.StringType }),
        ) { backStackEntry ->
            val sessionId = Uri.decode(backStackEntry.arguments?.getString("sessionId").orEmpty())
            LaunchedEffect(sessionId) {
                viewModel.openThread(sessionId)
            }
            DisposableEffect(sessionId) {
                onDispose { viewModel.closeThread() }
            }
            ThreadScreen(
                state = uiState.thread,
                onBack = { navController.popBackStack() },
                onOpenChanges = {
                    navController.navigate(Routes.changes(sessionId))
                },
                onRetry = viewModel::retryThread,
                onLoadOlder = viewModel::loadOlderMessages,
                onComposerChanged = viewModel::onComposerTextChanged,
                onSend = viewModel::sendCurrentMessage,
                onStop = viewModel::stopActiveSession,
                onAnswerAsk = viewModel::answerAsk,
            )
        }

        composable(
            route = Routes.CHANGES,
            arguments = listOf(navArgument("sessionId") { type = NavType.StringType }),
        ) { backStackEntry ->
            val sessionId = Uri.decode(backStackEntry.arguments?.getString("sessionId").orEmpty())
            LaunchedEffect(sessionId) {
                viewModel.openChanges(sessionId)
            }
            DisposableEffect(sessionId) {
                onDispose { viewModel.closeChanges() }
            }
            ChangesScreen(
                state = uiState.changes,
                onBack = { navController.popBackStack() },
                onRefresh = { viewModel.refreshChanges(sessionId) },
                onFileClick = { filePath ->
                    navController.navigate(Routes.diff(sessionId, filePath))
                },
            )
        }

        composable(
            route = Routes.DIFF,
            arguments = listOf(
                navArgument("sessionId") { type = NavType.StringType },
                navArgument("path") { type = NavType.StringType },
            ),
        ) { backStackEntry ->
            val sessionId = Uri.decode(backStackEntry.arguments?.getString("sessionId").orEmpty())
            val path = Uri.decode(backStackEntry.arguments?.getString("path").orEmpty())
            LaunchedEffect(sessionId, path) {
                viewModel.openFileDiff(sessionId, path)
            }
            FileDiffScreen(
                path = uiState.changes.selectedPath ?: path,
                diffText = uiState.changes.diffText,
                isLoading = uiState.changes.isLoadingDiff,
                errorMessage = uiState.changes.diffError,
                onBack = { navController.popBackStack() },
                onRetry = { viewModel.openFileDiff(sessionId, path) },
            )
        }

        composable(Routes.SETTINGS) {
            SettingsScreen(
                pairedConfig = uiState.pairedConfig,
                machineName = uiState.sessions.machineName,
                connectionStatus = uiState.connectionStatus,
                connectionDetail = uiState.connectionDetail,
                onBack = { navController.popBackStack() },
                onReconnect = viewModel::reconnectNow,
                onUnpair = viewModel::unpair,
            )
        }
    }
}
