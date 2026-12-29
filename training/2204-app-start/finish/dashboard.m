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
            % [matrust-app-body:end startupFcn]
        end

        % Callback: LoadButton.ButtonPushedFcn
        function LoadButtonPushed(app, event)
            % [matrust-app-body:start LoadButtonPushed]
            [file, folder] = uigetfile('*.mat');
            if isequal(file, 0), return, end
            drive = load(fullfile(folder, file));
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
            plot(app.DriveAxes, drive.time/60, drive.speed)
            xline(app.DriveAxes, moment, 'r', 'LineWidth', 2)
            xlabel(app.DriveAxes, 'Time (min)')
            ylabel(app.DriveAxes, 'Speed (m/s)')
            value = interp1(drive.time/60, drive.speed, moment, 'nearest', 'extrap');
            app.ReadoutLabel.Text = sprintf('%.0f min: %.2f m/s', moment, value);
            % [matrust-app-body:end TimeSliderValueChanging]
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
