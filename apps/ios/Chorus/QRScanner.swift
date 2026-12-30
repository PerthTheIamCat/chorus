import SwiftUI
import AVFoundation
import VisionKit

struct QRScanner: View {
    @Environment(\.dismiss) private var dismiss
    @State private var ready = false
    @State private var failed = false
    let onScan: (String) -> Void

    var body: some View {
        NavigationStack {
            Group {
                if failed {
                    ContentUnavailableView("ใช้กล้องไม่ได้", systemImage: "camera",
                        description: Text("ตรวจสอบสิทธิ์กล้องในการตั้งค่า หรือกลับไปวางลิงก์จาก Mac"))
                } else if ready {
                    Camera(onScan: onScan, failure: { failed = true })
                        .accessibilityLabel("หันกล้องไปที่รหัส QR บน Mac")
                } else {
                    ProgressView("กำลังเปิดกล้อง")
                }
            }
            .navigationTitle("สแกนรหัส QR บน Mac")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("ยกเลิก") { dismiss() } }
            .task {
                guard DataScannerViewController.isSupported,
                      await AVCaptureDevice.requestAccess(for: .video),
                      DataScannerViewController.isAvailable else { failed = true; return }
                ready = true
            }
        }
    }
}

private struct Camera: UIViewControllerRepresentable {
    let onScan: (String) -> Void
    let failure: () -> Void

    func makeCoordinator() -> Delegate { Delegate(self) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])],
                                                isHighlightingEnabled: true)
        scanner.delegate = context.coordinator
        Task { @MainActor in
            do { try scanner.startScanning() } catch { failure() }
        }
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}
    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Delegate) {
        scanner.stopScanning()
    }

    @MainActor final class Delegate: NSObject, DataScannerViewControllerDelegate {
        let camera: Camera
        var finished = false
        init(_ camera: Camera) { self.camera = camera }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            guard !finished, case .barcode(let code) = items.first, let value = code.payloadStringValue else { return }
            finished = true
            scanner.stopScanning()
            camera.onScan(value)
        }

        func dataScanner(_ scanner: DataScannerViewController,
                         becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            camera.failure()
        }
    }
}
