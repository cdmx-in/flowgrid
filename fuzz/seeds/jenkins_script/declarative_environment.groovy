pipeline {
  agent { docker 'golang:1.22' }
  environment {
    GOFLAGS = '-mod=readonly'
    GREETING = 'it\'s "fine"'
    DEPLOY_KEY = credentials('deploy-key')
    VERSION = "${env.BUILD_NUMBER}-rc"
  }
  stages {
    stage('Build') {
      environment { STAGE_ONLY = 'yes' }
      steps { sh 'go build ./...' }
    }
  }
}
