using System.Threading;
using System.Windows;
using System.Windows.Threading;

namespace GpanoApp;

public partial class App : Application
{
    private Mutex? _instanceMutex;

    protected override void OnStartup(StartupEventArgs e)
    {
        _instanceMutex = new Mutex(true, @"Local\GPano-Windows.SingleInstance", out var createdNew);
        if (!createdNew)
        {
            MessageBox.Show("GPano Windows is already running.", "GPano Windows", MessageBoxButton.OK, MessageBoxImage.Information);
            Shutdown();
            return;
        }

        base.OnStartup(e);
        ShutdownMode = ShutdownMode.OnExplicitShutdown;
        Dispatcher.BeginInvoke(new Action(BeginStartup), DispatcherPriority.ApplicationIdle);
    }

    private void BeginStartup()
    {
        var runtime = new RuntimeManager();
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

    protected override void OnExit(ExitEventArgs e)
    {
        try { _instanceMutex?.ReleaseMutex(); } catch (ApplicationException) { }
        _instanceMutex?.Dispose();
        base.OnExit(e);
    }
}
