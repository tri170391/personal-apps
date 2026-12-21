using System.ComponentModel;
using System.Diagnostics;
using System.Threading;
using System.Windows;
using System.Windows.Threading;

namespace GpanoApp;

public partial class App : Application
{
    private Mutex? _instanceMutex;
    private bool _elevated;

    protected override void OnStartup(StartupEventArgs e)
    {
        _elevated = e.Args.Any(arg => arg.Equals("--elevated", StringComparison.OrdinalIgnoreCase));
        if (!_elevated)
        {
            _instanceMutex = new Mutex(true, @"Local\GPano-Windows.SingleInstance", out var createdNew);
            if (!createdNew)
            {
                MessageBox.Show("GPano Windows is already running.", "GPano Windows", MessageBoxButton.OK, MessageBoxImage.Information);
                Shutdown();
                return;
            }
        }

        base.OnStartup(e);
        ShutdownMode = ShutdownMode.OnExplicitShutdown;
        Dispatcher.BeginInvoke(new Action(BeginStartup), DispatcherPriority.ApplicationIdle);
    }

    private void BeginStartup()
    {
        var runtime = new RuntimeManager();
        if (!runtime.IsApplicationFolderWritable())
        {
            if (!_elevated)
            {
                var answer = MessageBox.Show(
                    "GPano Windows stores its portable settings and downloaded runtime beside GPano.exe. The application folder is not writable.\n\nRestart GPano Windows as administrator?",
                    "GPano Windows needs write access",
                    MessageBoxButton.YesNo,
                    MessageBoxImage.Question);
                if (answer == MessageBoxResult.Yes)
                {
                    try
                    {
                        StartElevatedInstance();
                        Shutdown();
                        return;
                    }
                    catch (Win32Exception ex) when (ex.NativeErrorCode == 1223)
                    {
                        MessageBox.Show("Administrator permission was not granted. GPano Windows cannot write its portable runtime or settings.",
                            "GPano Windows", MessageBoxButton.OK, MessageBoxImage.Warning);
                    }
                    catch (Exception ex)
                    {
                        MessageBox.Show("GPano Windows could not restart with administrator rights.\n\n" + ex.Message,
                            "GPano Windows", MessageBoxButton.OK, MessageBoxImage.Error);
                    }
                }
            }
            else
            {
                MessageBox.Show("The application folder is still not writable. Move GPano Windows to a writable folder and try again.",
                    "GPano Windows", MessageBoxButton.OK, MessageBoxImage.Error);
            }
            Shutdown();
            return;
        }

        if (!runtime.IsInstalled())
        {
            var setup = new RuntimeSetupWindow(runtime);
            if (setup.ShowDialog() != true)
            {
                Shutdown();
                return;
            }
        }

        var window = new MainWindow();
        MainWindow = window;
        ShutdownMode = ShutdownMode.OnLastWindowClose;
        window.Show();
    }

    private static void StartElevatedInstance()
    {
        var executable = Environment.ProcessPath;
        if (string.IsNullOrWhiteSpace(executable))
            throw new InvalidOperationException("The GPano Windows executable path is unavailable.");
        var start = new ProcessStartInfo(executable)
        {
            UseShellExecute = true,
            Verb = "runas",
            Arguments = "--elevated",
            WorkingDirectory = AppContext.BaseDirectory
        };
        if (Process.Start(start) == null)
            throw new InvalidOperationException("Windows did not start the elevated GPano Windows process.");
    }

    protected override void OnExit(ExitEventArgs e)
    {
        try { _instanceMutex?.ReleaseMutex(); } catch (ApplicationException) { }
        _instanceMutex?.Dispose();
        base.OnExit(e);
    }
}
