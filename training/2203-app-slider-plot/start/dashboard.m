classdef dashboard < matlab.apps.AppBase
    % MatRust App Designer generated file (format v1)

    % Properties that correspond to app components
    properties (Access = public)
        UIFigure matlab.ui.Figure
        GridLayout matlab.ui.container.GridLayout
        LoadButton matlab.ui.control.Button
        FileLabel matlab.ui.control.Label
        DriveAxes matlab.ui.control.UIAxes
    end

    % Callbacks that handle component events
    methods (Access = private)

        % Callback: LoadButton.ButtonPushedFcn
        function LoadButtonPushed(app, event)
            % [matrust-app-body:start LoadButtonPushed]
            [file, folder] = uigetfile('*.mat');
            if isequal(file, 0), return, end
            drive = load(fullfile(folder, file));
            app.FileLabel.Text = file;
            plot(app.DriveAxes, drive.time/60, drive.speed)
            % [matrust-app-body:end LoadButtonPushed]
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

            app.UIFigure.Visible = 'on';
        end
    end

    % App creation and deletion
    methods (Access = public)

        % Construct app
        function app = dashboard
            createComponents(app)
            registerApp(app, app.UIFigure)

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
