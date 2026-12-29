classdef dashboard < matlab.apps.AppBase
    % MatRust App Designer generated file (format v1)

    % Properties that correspond to app components
    properties (Access = public)
        UIFigure matlab.ui.Figure
        GridLayout matlab.ui.container.GridLayout
        LoadButton matlab.ui.control.Button
        FileLabel matlab.ui.control.Label
        DriveAxes matlab.ui.control.UIAxes
        ReadoutLabel matlab.ui.control.Label
        TimeSlider matlab.ui.control.Slider
        ZoomSwitch matlab.ui.control.Switch
        QuantityList matlab.ui.control.DropDown
    end

    % Callbacks that handle component events
    methods (Access = private)

        % Code that executes after component creation
        function startupFcn(app)
            % [matrust-app-body:start startupFcn]
            if isfile('drive.mat')
                app.UIFigure.UserData = load('drive.mat');
                app.FileLabel.Text = 'drive.mat';
                app.TimeSlider.Value = 60;
                TimeSliderValueChanging(app, app.TimeSlider)
            end
            tabs = uitabgroup(app.GridLayout);
            tabs.Layout.Row = [2 7]; tabs.Layout.Column = [1 4];
            page1 = uigridlayout(uitab(tabs, 'Title', 'Drive'), [1 1]);
            page2 = uigridlayout(uitab(tabs, 'Title', 'Shaking'), [1 1]);
            app.DriveAxes.Parent = page1;
            ax = uiaxes(page2);
            v = load('vibration.mat');
            n = numel(v.shake);
            f = (0:n-1)*v.fs/n;
            before = 2*abs(fft(v.shake))/n;
            after = 2*abs(fft(clean_vibration(v.shake)))/n;
            plot(ax, f, before, f, after, 'LineWidth', 1.5)
            xlim(ax, [0 200])
            legend(ax, 'before', 'after')
            xlabel(ax, 'Frequency (Hz)')
            ylabel(ax, 'Strength (m/s^2)')
            % [matrust-app-body:end startupFcn]
        end

        % Callback: LoadButton.ButtonPushedFcn
        function LoadButtonPushed(app, event)
            % [matrust-app-body:start LoadButtonPushed]
            [file, folder] = uigetfile('*.mat');
            if isequal(file, 0), return, end
            drive = load(fullfile(folder, file));
            if ~all(isfield(drive, {'time', 'speed', 'current', 'temperature'}))
                uialert(app.UIFigure, 'This file holds no drive.', 'Wrong file')
                return
            end
            app.FileLabel.Text = file;
            app.UIFigure.UserData = drive;
            TimeSliderValueChanging(app, app.TimeSlider)
            % [matrust-app-body:end LoadButtonPushed]
        end

        % Callback: TimeSlider.ValueChangingFcn
        function TimeSliderValueChanging(app, event)
            % [matrust-app-body:start TimeSliderValueChanging]
            drive = app.UIFigure.UserData;
            if isempty(drive), return, end
            moment = event.Value;
            name = app.QuantityList.Value;
            y = drive.(lower(name));
            plot(app.DriveAxes, drive.time/60, y)
            xline(app.DriveAxes, moment, 'r', 'LineWidth', 2)
            xlabel(app.DriveAxes, 'Time (min)')
            units = struct('Speed', 'm/s', 'Current', 'A', 'Temperature', 'degC');
            ylabel(app.DriveAxes, [name ' (' units.(name) ')'])
            value = interp1(drive.time/60, y, moment, 'nearest', 'extrap');
            app.ReadoutLabel.Text = sprintf('%.0f min: %.2f %s', moment, value, units.(name));
            if strcmp(app.ZoomSwitch.Value, '10 min')
                xlim(app.DriveAxes, moment + [-5 5])
            end
            % [matrust-app-body:end TimeSliderValueChanging]
        end

        % Callback: ZoomSwitch.ValueChangedFcn
        function ZoomSwitchValueChanged(app, event)
            % [matrust-app-body:start ZoomSwitchValueChanged]
            TimeSliderValueChanging(app, app.TimeSlider)
            % [matrust-app-body:end ZoomSwitchValueChanged]
        end

        % Callback: QuantityList.ValueChangedFcn
        function QuantityListValueChanged(app, event)
            % [matrust-app-body:start QuantityListValueChanged]
            TimeSliderValueChanging(app, app.TimeSlider)
            % [matrust-app-body:end QuantityListValueChanged]
        end
    end

    % Component initialization
    methods (Access = private)

        % Create UIFigure and components
        function createComponents(app)
            app.UIFigure = uifigure('Visible', 'off');
            app.UIFigure.Position = [100 100 640 480];
            app.UIFigure.Name = 'Rover dashboard';

            app.GridLayout = uigridlayout(app.UIFigure);
            app.GridLayout.RowHeight = {'1x', '1x', '1x', '1x', '1x', '1x', '1x', '1x'};
            app.GridLayout.ColumnWidth = {'1x', '1x', '1x', '1x'};

            app.LoadButton = uibutton(app.GridLayout, 'push');
            app.LoadButton.Layout.Row = 1;
            app.LoadButton.Layout.Column = 1;
            app.LoadButton.Text = 'Load a drive';
            app.LoadButton.ButtonPushedFcn = createCallbackFcn(app, @LoadButtonPushed, true);

            app.FileLabel = uilabel(app.GridLayout);
            app.FileLabel.Layout.Row = 1;
            app.FileLabel.Layout.Column = 2;
            app.FileLabel.Text = 'No drive yet';

            app.DriveAxes = uiaxes(app.GridLayout);
            app.DriveAxes.Layout.Row = [2 7];
            app.DriveAxes.Layout.Column = [1 4];

            app.ReadoutLabel = uilabel(app.GridLayout);
            app.ReadoutLabel.Layout.Row = 8;
            app.ReadoutLabel.Layout.Column = 4;
            app.ReadoutLabel.Text = '-';

            app.TimeSlider = uislider(app.GridLayout);
            app.TimeSlider.Layout.Row = 8;
            app.TimeSlider.Layout.Column = [1 3];
            app.TimeSlider.Limits = [0 120];
            app.TimeSlider.Value = 0;
            app.TimeSlider.ValueChangingFcn = createCallbackFcn(app, @TimeSliderValueChanging, true);

            app.ZoomSwitch = uiswitch(app.GridLayout);
            app.ZoomSwitch.Layout.Row = 1;
            app.ZoomSwitch.Layout.Column = 4;
            app.ZoomSwitch.Items = {'Whole', '10 min'};
            app.ZoomSwitch.Value = 'Whole';
            app.ZoomSwitch.ValueChangedFcn = createCallbackFcn(app, @ZoomSwitchValueChanged, true);

            app.QuantityList = uidropdown(app.GridLayout);
            app.QuantityList.Layout.Row = 1;
            app.QuantityList.Layout.Column = 3;
            app.QuantityList.Items = {'Speed', 'Current', 'Temperature'};
            app.QuantityList.Value = 'Speed';
            app.QuantityList.ValueChangedFcn = createCallbackFcn(app, @QuantityListValueChanged, true);

            app.UIFigure.Visible = 'on';
        end
    end

    % App creation and deletion
    methods (Access = public)

        % Construct app
        function app = dashboard
            createComponents(app)
            registerApp(app, app.UIFigure)
            runStartupFcn(app, @startupFcn)

            if nargout == 0
                clear app
            end
        end

        % Code that executes before app deletion
        function delete(app)
            delete(app.UIFigure)
        end
    end
end
