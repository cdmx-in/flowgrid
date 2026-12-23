pipeline {
  agent { label 'linux && docker' }
  tools { maven 'M3' }
  parameters {
    string(name: 'TARGET', defaultValue: 'staging', description: 'where')
    booleanParam(name: 'DRY_RUN', defaultValue: true)
    choice(name: 'REGION', choices: ['eu', 'us'])
    password(name: 'PW', defaultValue: 'x')
  }
  triggers { cron('H 4 * * *'); pollSCM('H/5 * * * *') }
  options { timeout(time: 2, unit: 'HOURS'); disableConcurrentBuilds(); retry(3) }
  stages {
    stage('Build') { steps { sh 'make' ; archiveArtifacts artifacts: 'out/**' ; junit 'reports/*.xml' } }
    stage('Parallel checks') {
      parallel {
        stage('Unit') {
          agent {
            docker {
              image 'python:3.12'
              args '-v /var/run/docker.sock:/var/run/docker.sock'
            }
          }
          steps { sh 'pytest' }
        }
        stage('Lint') { steps { sh 'ruff check .' } }
      }
    }
    stage('Approve') { steps { input message: 'Ship it?' } }
    stage('Deploy') {
      when { branch 'main' }
      steps {
        withCredentials([string(credentialsId: 'tok', variable: 'TOKEN'), usernamePassword(credentialsId: 'reg', usernameVariable: 'U', passwordVariable: 'P')]) {
          sh './deploy.sh'
        }
      }
    }
  }
  post {
    always { sh 'cleanup.sh' }
    failure { mail to: 'team@example.invalid', subject: 'failed' }
  }
}
